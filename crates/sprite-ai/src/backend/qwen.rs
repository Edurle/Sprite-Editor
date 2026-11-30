//! Bailian, Alibaba's DashScope, and the Qwen Image models on it.
//!
//! A request carries the pictures as base64 in a message, the words after them, and the size written `宽*高`, with
//! a star. What comes back is the address of each picture, to be fetched; the service says whether it rewrote the
//! words, and gives its mark of the request in the answer itself.

use std::{sync::Arc, time::Instant};

use anyhow::Result;
use serde_json::{Value, json};

use super::{
    Backend, Sent,
    online::{self, Fetched, Got, Online},
};
use crate::{Cancel, Event, Kind, Outcome, catalog::Provider};

/// Where the multimodal models are asked.
const ASKED: &str = "/services/aigc/multimodal-generation/generation";

/// The service, asked over a [`Wire`](crate::http::Wire).
pub struct Qwen {
    online: Online,
}

impl Qwen {
    /// Asking `provider` with `key` over `wire`.
    pub fn new(provider: Provider, key: String, wire: Arc<dyn crate::http::Wire>) -> Result<Self> {
        Ok(Self {
            online: Online::new(provider, key, wire)?,
        })
    }

    /// The request for `sent` as it goes: the pictures, then the words, and the parameters.
    pub fn body(&self, sent: &Sent) -> Result<Value> {
        let mut content = Vec::new();
        for image in online::shown(sent) {
            content.push(json!({ "image": online::data_url(&image.png()?) }));
        }
        content.push(json!({ "text": sent.prompt }));
        let (w, h) = sent.size;
        let mut parameters = json!({ "size": format!("{w}*{h}"), "n": sent.count, "watermark": false });
        if let Some(seed) = sent.seed {
            parameters["seed"] = seed.into();
        }
        for (name, value) in online::declared(sent) {
            parameters[name] = value;
        }
        online::extra(&self.online.provider, &mut parameters);
        Ok(json!({
            "model": sent.model.called(),
            "input": { "messages": [{ "role": "user", "content": content }] },
            "parameters": parameters,
        }))
    }

    /// The answer read: the pictures fetched, and what the service said of the words.
    fn read(&self, value: &Value, mark: Option<String>, sink: &mut dyn FnMut(Event), cancel: &Cancel) -> Result<Got> {
        let said = self.online.kept(value.to_string().as_bytes());
        let nothing = |mark: &Option<String>| {
            Got::Failed(self.online.blamed(
                Kind::Server,
                "no picture in the answer".to_owned(),
                said.clone(),
                mark.clone(),
            ))
        };
        let Some(content) = value["output"]["choices"][0]["message"]["content"]
            .as_array()
            .filter(|content| !content.is_empty())
        else {
            return Ok(nothing(&mark));
        };
        let mut pictures = Vec::new();
        let mut notes = Vec::new();
        for item in content {
            if let Some(text) = item["text"].as_str().filter(|text| !text.trim().is_empty()) {
                notes.push(text.to_owned());
            }
            let Some(address) = item["image"].as_str() else {
                continue;
            };
            match self.online.one(address, sink, cancel)? {
                Fetched::One(picture) => pictures.push(picture),
                Fetched::Stopped => return Ok(Got::Stopped),
                Fetched::Failed(failure) => return Ok(Got::Failed(failure)),
            }
        }
        if pictures.is_empty() {
            return Ok(nothing(&mark));
        }
        // The service says whether it rewrote the words: `not_use` is that it did not.
        if value["output"]["rewrite_status"]
            .as_str()
            .is_some_and(|status| status != "not_use")
        {
            notes.push("the service rewrote the prompt".to_owned());
        }
        Ok(Got::Pictures(pictures, notes))
    }
}

impl Backend for Qwen {
    fn name(&self) -> &'static str {
        "qwen"
    }

    fn send(&self, sent: &Sent, sink: &mut dyn FnMut(Event), cancel: Cancel) -> Result<Outcome> {
        let started = Instant::now();
        let body = self.body(sent)?;
        let Some(came) = self.online.ask(ASKED, &body, sink, &cancel)? else {
            return Ok(Outcome::Stopped);
        };
        let (value, mark) = match came {
            Ok(came) => came,
            Err(failure) => return Ok(Outcome::Failed(failure)),
        };
        Ok(self.read(&value, mark, sink, &cancel)?.into_outcome(started))
    }
}

#[cfg(test)]
mod tests {
    use std::{sync::Arc, time::Duration};

    use serde_json::json;
    use sprite_core::SheetImage;

    use super::{ASKED, Qwen};
    use crate::{
        Cancel, Input, Kind, Outcome, Stage, Task,
        backend::{Backend, online::from_base64},
        fake::{Reply, Script, Scripted},
        testkit::{self, BLUE, KEYS, carried, catalog, failed, notes, pictures, provider, sent, stages, stop_later},
    };

    /// The service answering from a script, with the job it is asked.
    fn standing(task: Task) -> (Qwen, crate::backend::Sent, Scripted) {
        let catalog = catalog(Vec::new(), &KEYS);
        let sent = sent(&catalog, "qwen-2.1-turbo", task);
        let scripted = Scripted::new(Script::new());
        let qwen = Qwen::new(provider("qwen"), "sk-test".to_owned(), Arc::new(scripted.clone())).expect("the backend");
        (qwen, sent, scripted)
    }

    #[test]
    fn the_request_is_as_the_probe_sent_it() {
        let (qwen, mut sent, _) = standing(Task::Edit);
        sent.seed = Some(7);
        sent.params.insert("prompt_extend".to_owned(), false.into());
        let base = testkit::varied(1280, 960);
        sent.images = vec![Input::Base(base.clone())];
        assert_eq!(
            qwen.body(&sent).expect("the request"),
            json!({
                "model": "qwen-image-2.1-turbo",
                "input": { "messages": [{ "role": "user", "content": [
                    { "image": carried(&base) },
                    { "text": "a blue slime" },
                ] }] },
                "parameters": {
                    "size": "1280*960",
                    "n": 1,
                    "watermark": false,
                    "seed": 7,
                    "prompt_extend": false,
                },
            }),
            "the size with a star, no watermark, the seed, and the one switch"
        );
        // Every picture shown goes in, in its order; the references among them too.
        sent.images.push(Input::Reference(testkit::flat(4, 4, BLUE)));
        assert_eq!(
            qwen.body(&sent).expect("the request")["input"]["messages"][0]["content"]
                .as_array()
                .expect("a list")
                .len(),
            3
        );
        // With no seed there is none; a count said goes; the switch goes as set, and as its default otherwise.
        sent.seed = None;
        sent.count = 3;
        sent.params.insert("prompt_extend".to_owned(), true.into());
        let body = qwen.body(&sent).expect("the request");
        assert!(body["parameters"].get("seed").is_none());
        assert_eq!(
            (
                body["parameters"]["n"].clone(),
                body["parameters"]["prompt_extend"].clone()
            ),
            (json!(3), json!(true))
        );
        sent.params.clear();
        assert_eq!(
            qwen.body(&sent).expect("the request")["parameters"]["prompt_extend"],
            false,
            "the default"
        );
    }

    #[test]
    fn what_comes_back_is_fetched_from_its_address_with_no_key_and_said_as_it_goes() {
        let (qwen, sent, scripted) = standing(Task::Generate);
        scripted.with("/picture/", vec![Reply::flat(1280, 960, BLUE)]).with(
            ASKED,
            vec![Reply::ok(json!({
                "output": {
                    "choices": [{ "message": { "content": [
                        { "image": "http://127.0.0.1/picture/one.png", "type": "image" },
                        { "text": "a slime, bluer" }
                    ] } }],
                    "rewrite_status": "not_use"
                },
                "request_id": "req-1"
            }))],
        );
        let mut events = Vec::new();
        let outcome = qwen
            .send(&sent, &mut |event| events.push(event), Cancel::default())
            .expect("the run itself went");
        let came = pictures(&outcome);
        assert_eq!(came.len(), 1);
        assert_eq!(
            (came[0].image.w, came[0].image.h, came[0].image.pixel(640, 480)),
            (1280, 960, Some(BLUE))
        );
        assert!(
            came[0].png.starts_with(&[0x89, b'P', b'N', b'G']),
            "the bytes are the service's own"
        );
        assert_eq!(notes(&outcome), ["a slime, bluer"], "a rewrite not used is no news");
        assert_eq!(stages(&events), [Stage::Working, Stage::Downloading]);
        // Asked once with the key, and once for the picture without it.
        let asked = scripted.asked();
        assert_eq!(asked.len(), 2);
        assert_eq!(
            (asked[0].method.as_str(), asked[0].path.as_str()),
            ("POST", "/v1/services/aigc/multimodal-generation/generation")
        );
        assert_eq!(asked[0].header("authorization"), Some("Bearer sk-test"));
        assert_eq!(
            (asked[1].method.as_str(), asked[1].path.as_str(), asked[1].headers.len()),
            ("GET", "/picture/one.png", 0)
        );
        // A picture from words alone shows none: the words alone are the message.
        let content = &asked[0].json().expect("JSON")["input"]["messages"][0]["content"];
        assert_eq!(content.as_array().expect("a list").len(), 1);
        assert_eq!(content[0]["text"], "a blue slime");
    }

    #[test]
    fn the_picture_shown_is_in_the_request_as_the_png_it_is() {
        let (qwen, sent, scripted) = standing(Task::Edit);
        scripted.with("/p/", vec![Reply::flat(1280, 960, BLUE)]).with(
            ASKED,
            vec![Reply::ok(json!({"output": {"choices": [{"message": {"content": [
                { "image": "http://127.0.0.1/p/one.png" }
            ]}}]}}))],
        );
        let outcome = qwen
            .send(&sent, &mut |_| {}, Cancel::default())
            .expect("the run itself went");
        assert_eq!(pictures(&outcome).len(), 1);
        // What went out is the picture shown, as a PNG inside the data address, and the words after it.
        let content = &scripted.bodies_at(ASKED)[0]["input"]["messages"][0]["content"];
        let shown = from_base64(
            content[0]["image"]
                .as_str()
                .expect("a picture")
                .trim_start_matches("data:image/png;base64,"),
        )
        .expect("base64");
        assert_eq!(SheetImage::from_png(&shown).expect("a PNG"), *sent.images[0].image());
        assert_eq!(content[1]["text"], "a blue slime");
    }

    #[test]
    fn a_rewrite_and_each_refusal_are_read() {
        let (qwen, sent, scripted) = standing(Task::Generate);
        scripted.with("/p/", vec![Reply::flat(1280, 960, BLUE)]).with(ASKED, vec![
            Reply::ok(json!({"output": {"choices": [{"message": {"content": [
                { "image": "http://127.0.0.1/p/one.png" }, { "image": "http://127.0.0.1/p/two.png" }
            ]}}], "rewrite_status": "use"}})),
            Reply::refused(401, "InvalidApiKey", "Invalid API-key provided."),
            Reply::Json(400, json!({"code": "DataInspectionFailed", "message": "Output data may contain inappropriate content.", "request_id": "req-9"})),
            Reply::Bytes(502, "text/plain", b"<html>bad gateway</html>".to_vec()),
            Reply::ok(json!({"output": {"choices": [{"message": {"content": [{"text": "no picture here"}]}}]}})),
            Reply::Bytes(200, "text/html", b"<html>not json</html>".to_vec()),
            Reply::HangUp,
            Reply::Hold(Duration::from_secs(60), Box::new(Reply::ok(json!({})))),
            Reply::ok(json!({"output": {"choices": [{"message": {"content": [
                { "image": "http://127.0.0.1/bad/one.png" }
            ]}}]}})),
        ]);
        scripted.with("/bad/", vec![Reply::Bytes(200, "image/png", b"not a picture".to_vec())]);
        // Two pictures, and that the prompt was rewritten.
        let run = || {
            let mut events = Vec::new();
            qwen.send(&sent, &mut |event| events.push(event), Cancel::default())
                .expect("the run itself went")
        };
        let outcome = run();
        assert_eq!(pictures(&outcome).len(), 2);
        assert_eq!(notes(&outcome), ["the service rewrote the prompt"]);
        // The key.
        let failure = failed(&run());
        assert_eq!(failure.kind, Kind::Auth);
        assert_eq!(failure.message, "the service answered 401: Invalid API-key provided.");
        // The key is not in what is kept of the answer, had the service echoed it; the mark comes from the headers.
        assert!(
            failure.raw.contains("InvalidApiKey") && !failure.raw.contains("sk-test"),
            "{failure:?}"
        );
        assert_eq!(failure.request_id.as_deref(), Some("fake-in-memory"));
        // The review, judged by the service's own words.
        let failure = failed(&run());
        assert_eq!(failure.kind, Kind::Refused);
        assert_eq!(
            failure.message,
            "the service answered 400: Output data may contain inappropriate content."
        );
        // The service, as it said it.
        let failure = failed(&run());
        assert_eq!(failure.kind, Kind::Server);
        assert_eq!(failure.raw, "<html>bad gateway</html>");
        // Nothing in the answer, and an answer that is no JSON.
        let failure = failed(&run());
        assert_eq!(
            (failure.kind, failure.message.as_str()),
            (Kind::Server, "no picture in the answer")
        );
        let failure = failed(&run());
        assert_eq!(failure.kind, Kind::Server);
        assert!(failure.message.starts_with("the answer is not JSON"), "{failure:?}");
        // Not reached, nothing in time, and a picture that is none.
        let failure = failed(&run());
        assert_eq!(failure.kind, Kind::Network);
        let failure = failed(&run());
        assert_eq!(failure.kind, Kind::TimedOut);
        let failure = failed(&run());
        assert_eq!(failure.kind, Kind::Server);
        assert!(failure.message.contains("cannot be read"), "{failure:?}");
        assert_eq!(scripted.asked_at(ASKED).len(), 9);
    }

    #[test]
    fn stopped_while_waiting_is_stopped_at_once_and_nothing_is_fetched() {
        let (qwen, sent, scripted) = standing(Task::Generate);
        scripted.with(
            ASKED,
            vec![Reply::Hold(
                Duration::from_millis(600),
                Box::new(Reply::ok(json!({
                    "output": {"choices": [{"message": {"content": [{"image": "http://127.0.0.1/never.png"}]}}]}
                }))),
            )],
        );
        let cancel = Cancel::default();
        stop_later(cancel.clone(), Duration::from_millis(100));
        let started = std::time::Instant::now();
        let outcome = qwen.send(&sent, &mut |_| {}, cancel).expect("the run itself went");
        assert!(matches!(outcome, Outcome::Stopped), "{outcome:?}");
        assert!(
            started.elapsed() < Duration::from_millis(500),
            "not waited out: {:?}",
            started.elapsed()
        );
        assert_eq!(scripted.asked_at("/never.png").len(), 0);
    }
}
