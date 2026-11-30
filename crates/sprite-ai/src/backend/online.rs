//! What the three services have in common: sending and waiting, fetching a picture, and reading a refusal.

use std::{
    result::Result as StdResult,
    sync::{
        Arc,
        mpsc::{RecvTimeoutError, channel},
    },
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result};
use base64::Engine as _;
use serde_json::Value;
use sprite_core::SheetImage;

use crate::{
    Cancel, Event, LayerPiece, Outcome, Stage,
    backend::Sent,
    catalog::Provider,
    events::{Failure, Kind, Picture},
    http::{Answer, Unreached, Wire, takes_a_key},
};

/// How often the one waiting for an answer looks whether it was asked to stop.
const TICK: Duration = Duration::from_millis(100);

/// How much of what a service said is kept when it refused, in characters.
const KEPT: usize = 2000;

/// What a service's answer came to, or why none came.
pub(crate) type Came<T> = StdResult<T, Unreached>;

/// A service asked for a model: where, with what key, over what.
pub(crate) struct Online {
    pub provider: Provider,
    key: String,
    wire: Arc<dyn Wire>,
}

impl Online {
    /// Asking `provider` with `key` over `wire`. The key goes to that address alone, and only over HTTPS or to
    /// this machine.
    pub(crate) fn new(provider: Provider, key: String, wire: Arc<dyn Wire>) -> Result<Self> {
        takes_a_key(&provider.url(""))?;
        Ok(Self { provider, key, wire })
    }

    /// How long the service is waited for.
    pub(crate) fn timeout(&self) -> Duration {
        Duration::from_secs(self.provider.timeout.max(1))
    }

    /// `body` to the provider at `path`, and the answer when it comes. `None`: stopped while waiting, and the
    /// service is left to finish its request on its own time.
    pub(crate) fn post(&self, path: &str, body: &Value, cancel: &Cancel) -> Result<Option<Came<Answer>>> {
        let url = self.provider.url(path);
        let bytes = serde_json::to_vec(body).context("the request cannot be written as JSON")?;
        log::debug!(
            "ai: asking {} at {} with {} KB",
            self.provider.protocol,
            path,
            bytes.len() / 1024
        );
        let (wire, key, timeout) = (Arc::clone(&self.wire), self.key.clone(), self.timeout());
        let (tx, rx) = channel();
        // The one that sends has the only other copy of the key, and lets go of it when the request is made.
        thread::spawn(move || {
            let _ = tx.send(wire.post(&url, &key, &bytes, timeout));
        });
        Ok(waited(rx, cancel))
    }

    /// What is at `url`, a picture's address of the service's; no key goes with it.
    pub(crate) fn fetch(
        &self,
        url: &str,
        sink: &mut dyn FnMut(Event),
        cancel: &Cancel,
    ) -> Result<Option<Came<Vec<u8>>>> {
        sink(Event::Stage(Stage::Downloading));
        let (wire, timeout) = (Arc::clone(&self.wire), self.timeout());
        let url = url.to_owned();
        let (tx, rx) = channel();
        thread::spawn(move || {
            let _ = tx.send(wire.get(&url, timeout));
        });
        Ok(waited(rx, cancel))
    }

    /// The whole of asking: sent, waited for, and read; said to be at work while it is waited for. `None` when
    /// stopped on the way; otherwise the service's answer as JSON, with its mark of the request, or the failure.
    pub(crate) fn ask(
        &self,
        path: &str,
        body: &Value,
        sink: &mut dyn FnMut(Event),
        cancel: &Cancel,
    ) -> Result<Option<StdResult<(Value, Option<String>), Failure>>> {
        sink(Event::Stage(Stage::Working));
        let Some(came) = self.post(path, body, cancel)? else {
            return Ok(None);
        };
        let answer = match came {
            Ok(answer) => answer,
            Err(unreached) => return Ok(Some(Err(self.unreached(unreached)))),
        };
        if answer.status != 200 {
            return Ok(Some(Err(self.refused(answer))));
        }
        let mark = answer.request_id.clone();
        Ok(Some(match serde_json::from_slice::<Value>(&answer.body) {
            Ok(value) => Ok((value, mark)),
            Err(_) => Err(self.blamed(
                Kind::Server,
                format!("the answer is not JSON: {}", self.kept(&answer.body)),
                String::new(),
                mark,
            )),
        }))
    }

    /// The picture at `address`, fetched and read; stopped on the way, or failed for either.
    pub(crate) fn one(&self, address: &str, sink: &mut dyn FnMut(Event), cancel: &Cancel) -> Result<Fetched> {
        let Some(came) = self.fetch(address, sink, cancel)? else {
            return Ok(Fetched::Stopped);
        };
        let bytes = match came {
            Ok(bytes) => bytes,
            Err(unreached) => return Ok(Fetched::Failed(self.unreached(unreached))),
        };
        // Read first, and only then handed over as a picture: the bytes are kept as the service wrote them.
        match SheetImage::from_png(&bytes) {
            Ok(image) => Ok(Fetched::One(Picture { png: bytes, image })),
            Err(error) => Ok(Fetched::Failed(self.blamed(
                Kind::Server,
                format!("the picture the service gave cannot be read: {error:#}"),
                String::new(),
                None,
            ))),
        }
    }

    /// The failure of an answer that is not the one hoped for: whose fault, from the status and the service's
    /// own words, which are kept as they were said.
    pub(crate) fn refused(&self, answer: Answer) -> Failure {
        let said = read(&answer.body);
        let kept = self.kept(&answer.body);
        let message = said
            .message
            .clone()
            .unwrap_or_else(|| format!("it said nothing of why: {kept}"));
        let mut failure = self.blamed(
            kind_of(answer.status, said.code.as_deref().unwrap_or(""), &message),
            format!("the service answered {}: {message}", answer.status),
            kept,
            answer.request_id,
        );
        failure.request_id = failure.request_id.or(said.request_id);
        failure
    }

    /// A failure found here, with the mark of the request it belongs to.
    pub(crate) fn blamed(&self, kind: Kind, message: String, raw: String, request_id: Option<String>) -> Failure {
        Failure {
            kind,
            message: self.without_key(message),
            raw: self.without_key(raw),
            request_id,
            dir: None,
            again: false,
        }
    }

    /// The failure of nothing coming back at all.
    pub(crate) fn unreached(&self, unreached: Unreached) -> Failure {
        Failure::here(
            if unreached.timed_out {
                Kind::TimedOut
            } else {
                Kind::Network
            },
            unreached.message,
        )
    }

    /// What a service said as text, for keeping: so many characters, and the key out of it should the service
    /// have echoed it.
    pub(crate) fn kept(&self, body: &[u8]) -> String {
        self.without_key(String::from_utf8_lossy(body).chars().take(KEPT).collect())
    }

    /// `said` with the key nowhere in it.
    pub(crate) fn without_key(&self, said: String) -> String {
        if self.key.is_empty() {
            said
        } else {
            said.replace(&self.key, "…")
        }
    }
}

/// Waits for what the one sending answers, looking every [`TICK`] whether it was asked to stop; `None` when it
/// was, whatever becomes of the request.
fn waited<T>(rx: std::sync::mpsc::Receiver<Came<T>>, cancel: &Cancel) -> Option<Came<T>> {
    loop {
        if cancel.asked() {
            return None;
        }
        match rx.recv_timeout(TICK) {
            Ok(came) => return Some(came),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                return Some(Err(Unreached::network("the one sending ended without an answer")));
            }
        }
    }
}

/// What became of fetching one picture.
pub(crate) enum Fetched {
    One(Picture),
    Stopped,
    Failed(Failure),
}

/// What became of reading an answer.
pub(crate) enum Got {
    /// The pictures asked for, and what the service said of them.
    Pictures(Vec<Picture>, Vec<String>),
    /// The layers of a picture split into layers, by the order the service stacks them.
    Layers(Vec<LayerPiece>),
    Stopped,
    Failed(Failure),
}

impl Got {
    /// The outcome of a run that began at `started`.
    pub(crate) fn into_outcome(self, started: Instant) -> Outcome {
        let seconds = started.elapsed().as_secs_f64();
        match self {
            Self::Pictures(pictures, notes) => Outcome::Done {
                pictures,
                layers: Vec::new(),
                notes,
                again: false,
                seconds,
            },
            Self::Layers(layers) => Outcome::Done {
                pictures: Vec::new(),
                layers,
                notes: Vec::new(),
                again: false,
                seconds,
            },
            Self::Stopped => Outcome::Stopped,
            Self::Failed(failure) => Outcome::Failed(failure),
        }
    }
}

/// What a service said in refusing, as well as it can be made out.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Said {
    pub code: Option<String>,
    pub message: Option<String>,
    pub request_id: Option<String>,
}

/// A string as it is, a number as its digits; anything else nothing.
fn words(value: &Value) -> Option<String> {
    match value {
        Value::String(said) => Some(said.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

/// The code, the message and the request's mark in a refusal, whichever of the services' ways of saying them.
pub(crate) fn read(body: &[u8]) -> Said {
    let Ok(value) = serde_json::from_slice::<Value>(body) else {
        return Said::default();
    };
    let error = &value["error"];
    Said {
        code: words(&error["code"])
            .or_else(|| words(&value["code"]))
            .or_else(|| words(&value["base_resp"]["status_code"])),
        message: words(&error["message"])
            .or_else(|| words(&value["message"]))
            .or_else(|| words(&value["msg"]))
            .or_else(|| words(&value["base_resp"]["status_msg"]))
            .or_else(|| error.as_str().map(str::to_owned)),
        request_id: words(&value["request_id"]),
    }
}

/// Who is to blame for a refusal, as the status and the service's own words say.
pub(crate) fn kind_of(status: u16, code: &str, message: &str) -> Kind {
    let said = format!("{} {message}", code.to_ascii_lowercase()).to_ascii_lowercase();
    // What the service's review would not have, named by each of them in its own words.
    if [
        "sensitive",
        "inspection",
        "moderation",
        "content_filter",
        "contentfilter",
        "inappropriate",
        "risk",
        "policy",
    ]
    .iter()
    .any(|word| said.contains(word))
    {
        return Kind::Refused;
    }
    // A model not switched on for the account.
    if said.contains("notopen") || said.contains("not_open") || said.contains("not activated") {
        return Kind::NotActivated;
    }
    // The account's credit.
    if status == 402
        || [
            "arrear",
            "overdue",
            "balance",
            "allocationquota",
            "insufficient_quota",
            "out of credit",
        ]
        .iter()
        .any(|word| said.contains(word))
    {
        return Kind::Quota;
    }
    match status {
        401 | 403 => Kind::Auth,
        429 => Kind::RateLimited,
        408 | 504 => Kind::TimedOut,
        500..=599 => {
            if said.contains("timeout") {
                Kind::TimedOut
            } else {
                Kind::Server
            }
        }
        400 | 404 | 422 => Kind::Invalid,
        _ => Kind::Server,
    }
}

/// A picture as the request carries it: the bytes of its PNG in base64, said to be a PNG.
pub(crate) fn data_url(png: &[u8]) -> String {
    format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(png)
    )
}

/// The bytes of a picture a service gave in base64.
pub(crate) fn from_base64(said: &str) -> Option<Vec<u8>> {
    base64::engine::general_purpose::STANDARD
        .decode(said.trim())
        .ok()
        .filter(|bytes| !bytes.is_empty())
}

/// A picture from the bytes a service gave in base64; `None` when it is not one.
pub(crate) fn picture_in_base64(said: &str) -> Option<Picture> {
    let png = from_base64(said)?;
    let image = SheetImage::from_png(&png).ok()?;
    Some(Picture { png, image })
}

/// Every picture the model is shown, in its order.
pub(crate) fn shown(sent: &Sent) -> Vec<&SheetImage> {
    sent.images.iter().map(|input| input.image()).collect()
}

/// The model's own parameters as the job set them, or as their defaults have them.
pub(crate) fn declared(sent: &Sent) -> serde_json::Map<String, Value> {
    sent.model
        .params
        .iter()
        .map(|param| {
            (
                param.name.clone(),
                sent.params
                    .get(&param.name)
                    .cloned()
                    .unwrap_or_else(|| param.default.clone()),
            )
        })
        .collect()
}

/// Whatever else the provider's file said, over what was built.
pub(crate) fn extra(provider: &Provider, into: &mut Value) {
    if let Some(object) = into.as_object_mut() {
        for (name, value) in &provider.extra {
            object.insert(name.clone(), value.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::Kind;

    use super::{KEPT, Online, Said, data_url, from_base64, kind_of, read};

    #[test]
    fn each_service_s_refusal_is_read_whichever_way_it_says_it() {
        // The Ark.
        assert_eq!(
            read(br#"{"error":{"code":"ModelNotOpen","message":"The model has not been activated","type":"NotOpen"}}"#),
            Said {
                code: Some("ModelNotOpen".to_owned()),
                message: Some("The model has not been activated".to_owned()),
                request_id: None,
            }
        );
        // Bailian.
        assert_eq!(
            read(br#"{"code":"InvalidApiKey","message":"Invalid API-key provided.","request_id":"req-7"}"#),
            Said {
                code: Some("InvalidApiKey".to_owned()),
                message: Some("Invalid API-key provided.".to_owned()),
                request_id: Some("req-7".to_owned()),
            }
        );
        // MiniMax's platform way, with a number for a code, and its other way with the code after.
        assert_eq!(
            read(br#"{"base_resp":{"status_code":1004,"status_msg":"login fail"}}"#),
            Said {
                code: Some("1004".to_owned()),
                message: Some("login fail".to_owned()),
                request_id: None,
            }
        );
        assert_eq!(
            read(br#"{"error":{"message":"invalid api key","type":"invalid_request_error","code":"invalid_api_key"}}"#)
                .code
                .as_deref(),
            Some("invalid_api_key")
        );
        // A string for the error, and nothing that can be read.
        assert_eq!(
            read(br#"{"error":"something broke"}"#).message.as_deref(),
            Some("something broke")
        );
        assert_eq!(read(b"<html>502 Bad Gateway</html>"), Said::default());
        assert_eq!(read(b""), Said::default());
    }

    #[test]
    fn who_is_to_blame_is_read_from_the_status_and_the_words_together() {
        // The key, the credit, the rate, the time and the service.
        assert_eq!(kind_of(401, "InvalidApiKey", "Invalid API-key provided."), Kind::Auth);
        assert_eq!(kind_of(403, "AccessDenied", ""), Kind::Auth);
        assert_eq!(kind_of(402, "", "balance is not enough"), Kind::Quota);
        assert_eq!(
            kind_of(402, "AccountOverdueError", "The account is overdue"),
            Kind::Quota
        );
        assert_eq!(
            kind_of(
                403,
                "Arrearage",
                "Access Denied, please make sure your account is in good standing"
            ),
            Kind::Quota
        );
        assert_eq!(
            kind_of(429, "Throttling.AllocationQuota", "free quota is exhausted"),
            Kind::Quota
        );
        assert_eq!(
            kind_of(429, "RateLimitExceeded", "The request is rate limited"),
            Kind::RateLimited
        );
        assert_eq!(kind_of(429, "Throttling.RateQuota", ""), Kind::RateLimited);
        assert_eq!(kind_of(504, "ResponseTimeout", ""), Kind::TimedOut);
        assert_eq!(kind_of(500, "", "timeout"), Kind::TimedOut);
        assert_eq!(kind_of(500, "InternalServiceError", ""), Kind::Server);
        assert_eq!(kind_of(503, "", ""), Kind::Server);
        assert_eq!(kind_of(408, "", ""), Kind::TimedOut);
        // Not switched on, and the model's name wrong.
        assert_eq!(
            kind_of(404, "ModelNotOpen", "The model `x` has not been activated"),
            Kind::NotActivated
        );
        assert_eq!(
            kind_of(404, "InvalidEndpointOrModel.NotFound", "The model `x` does not exist"),
            Kind::Invalid
        );
        assert_eq!(kind_of(404, "", ""), Kind::Invalid);
        // The review, in each one's words, whatever the status.
        assert_eq!(
            kind_of(
                400,
                "OutputImageSensitiveContentDetected",
                "The output image is sensitive"
            ),
            Kind::Refused
        );
        assert_eq!(kind_of(400, "InputTextSensitiveContentDetected", ""), Kind::Refused);
        assert_eq!(
            kind_of(
                400,
                "DataInspectionFailed",
                "Output data may contain inappropriate content"
            ),
            Kind::Refused
        );
        assert_eq!(
            kind_of(422, "2038238", "content involves sensitive information"),
            Kind::Refused
        );
        assert_eq!(
            kind_of(422, "", ""),
            Kind::Invalid,
            "422 with nothing said of content is a wrong ask"
        );
        assert_eq!(kind_of(429, "insufficient_quota", ""), Kind::Quota);
        // A status that says nothing here is the service's fault.
        assert_eq!(kind_of(318, "", ""), Kind::Server);
    }

    #[test]
    fn a_refusal_keeps_the_mark_from_the_headers_or_failing_that_from_the_answer_and_never_the_key() {
        use crate::catalog::Provider;
        use crate::http::Answer;
        let online = Online::new(
            provider(),
            "sk-the-key".to_owned(),
            std::sync::Arc::new(crate::fake::Scripted::default()),
        )
        .expect("this machine");
        let refused = online.refused(Answer {
            status: 400,
            body: br#"{"code":"InvalidParameter","message":"the key sk-the-key is not a size","request_id":"req-5"}"#
                .to_vec(),
            request_id: None,
        });
        assert_eq!(refused.kind, Kind::Invalid);
        assert_eq!(
            refused.request_id.as_deref(),
            Some("req-5"),
            "from the answer, there being no header"
        );
        assert_eq!(
            refused.raw,
            r#"{"code":"InvalidParameter","message":"the key … is not a size","request_id":"req-5"}"#
        );
        assert_eq!(refused.message, "the service answered 400: the key … is not a size");
        // A header's mark stands first, and what is kept is cut so long as it goes on.
        let long = Online::new(
            provider(),
            "k".to_owned(),
            std::sync::Arc::new(crate::fake::Scripted::default()),
        )
        .expect("this machine");
        let refused = long.refused(Answer {
            status: 500,
            body: vec![b'x'; 10_000],
            request_id: Some("log-id".to_owned()),
        });
        assert_eq!(
            (refused.kind, refused.request_id.as_deref(), refused.raw.len()),
            (Kind::Server, Some("log-id"), KEPT)
        );
        assert_eq!(
            long.refused(Answer {
                status: 429,
                body: b"<html>busy</html>".to_vec(),
                request_id: None
            })
            .message,
            "the service answered 429: it said nothing of why: <html>busy</html>"
        );
        // Over a socket to anywhere but this machine the key does not go.
        let far = Provider {
            base_url: "http://ark.example.com/api".to_owned(),
            ..provider()
        };
        assert!(
            Online::new(
                far,
                "k".to_owned(),
                std::sync::Arc::new(crate::fake::Scripted::default())
            )
            .is_err()
        );

        fn provider() -> Provider {
            Provider {
                protocol: "qwen".to_owned(),
                base_url: "http://127.0.0.1:9/v1".to_owned(),
                api_key: None,
                timeout: 5,
                extra: Default::default(),
            }
        }
    }

    #[test]
    fn a_picture_goes_into_the_request_as_base64_and_comes_back_out_of_it() {
        let png = [0x89, b'P', b'N', b'G', 1, 2, 3];
        let url = data_url(&png);
        assert!(url.starts_with("data:image/png;base64,"));
        assert_eq!(
            from_base64(&url["data:image/png;base64,".len()..]).as_deref(),
            Some(png.as_slice())
        );
        assert_eq!(from_base64("not base64!"), None);
        assert_eq!(from_base64(""), None);
        // What is no picture is not given back as one.
        assert!(super::picture_in_base64(&url).is_none());
        assert!(super::picture_in_base64("AAAA").is_none());
    }
}
