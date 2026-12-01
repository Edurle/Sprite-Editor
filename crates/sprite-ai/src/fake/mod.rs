//! A stand-in for the services, answering from a script.
//!
//! [`Script`] says what is answered to a path, in order, and keeps what was asked. [`Scripted`] answers as a
//! [`Wire`](crate::http::Wire) straight from it, with nothing sent anywhere, for the tests of the backends.
//! [`server::Server`] answers the same over a socket on this machine, for what runs the real layer.

pub mod server;

use std::{collections::VecDeque, sync::Arc, time::Duration};

use serde_json::Value;
use sprite_core::SheetImage;

use crate::http::{Answer, Unreached, Wire};

/// One answer of a script.
#[derive(Clone, Debug)]
pub enum Reply {
    /// This status, and this as JSON.
    Json(u16, Value),
    /// This status, these bytes, said to be of this type.
    Bytes(u16, &'static str, Vec<u8>),
    /// 200 with a picture of one colour, as large as the request says it is: its `size`, written `WxH` or `W*H`,
    /// at the top of the request or, as Bailian has it, among its `parameters`.
    /// A picture fetched from an address says no size of its own, and comes as large as the last request did;
    /// where nothing ever said one, 64 x 64.
    Asked([u8; 4]),
    /// Say nothing this long, then answer as the one after would.
    Hold(Duration, Box<Reply>),
    /// End the connection without a word.
    HangUp,
}

impl Reply {
    /// 200 with this as JSON.
    pub fn ok(body: Value) -> Self {
        Self::Json(200, body)
    }

    /// 200 with a picture as a PNG, as a service hands one back from an address.
    pub fn png(image: &SheetImage) -> Self {
        Self::Bytes(200, "image/png", image.png().expect("the picture as a PNG"))
    }

    /// 200 with a picture of one colour, `w x h`.
    pub fn flat(w: i32, h: i32, bgra: [u8; 4]) -> Self {
        Self::png(&flat(w, h, bgra))
    }

    /// 200 with a picture of one colour, as large as the request it answers says; see [`Self::Asked`].
    pub fn as_asked(bgra: [u8; 4]) -> Self {
        Self::Asked(bgra)
    }

    /// A refusal with a code and a message, as a service that answers `{"error": {"code", "message"}}`.
    pub fn refused(status: u16, code: &str, message: &str) -> Self {
        Self::Json(
            status,
            serde_json::json!({ "error": { "code": code, "message": message } }),
        )
    }
}

/// The picture a request carries, at the JSON `pointer` in its body, read back out of its data address; for
/// whoever holds what was asked and wants to see what the service was shown.
pub fn shown_in(request: &Value, pointer: &str) -> SheetImage {
    let address = request
        .pointer(pointer)
        .and_then(|value| value.as_str())
        .expect("a picture in the request");
    let bytes = crate::backend::online::from_base64(address.trim_start_matches("data:image/png;base64,"))
        .expect("the picture as base64");
    SheetImage::from_png(&bytes).expect("the picture as a PNG")
}

/// A picture `w x h` of one colour.
pub fn flat(w: i32, h: i32, bgra: [u8; 4]) -> SheetImage {
    let mut image = SheetImage::new(w.max(0), h.max(0));
    for pixel in image.bgra.chunks_exact_mut(4) {
        pixel.copy_from_slice(&bgra);
    }
    image
}

/// The size a request says, as the services take it: `WxH` with a letter between, or `W*H` with a star.
fn size_of(said: &str) -> Option<(i32, i32)> {
    let said = said.trim();
    let at = said.find(['x', 'X', '*'])?;
    let side = |side: &str| side.trim().parse::<i32>().ok().filter(|side| *side > 0);
    Some((side(&said[..at])?, side(&said[at + 1..])?))
}

/// What was asked of the stand-in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asked {
    pub method: String,
    /// The path, with whatever follows the `?`.
    pub path: String,
    /// The headers, their names in small letters.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Asked {
    /// What a header says, when it is there.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(said, _)| said == name)
            .map(|(_, value)| value.as_str())
    }

    /// The body as JSON; `None` when it is not.
    pub fn json(&self) -> Option<Value> {
        serde_json::from_slice(&self.body).ok()
    }
}

/// What is answered to a path: so many answers in order, and then the last of them for ever.
#[derive(Debug)]
struct Route {
    path: String,
    replies: VecDeque<Reply>,
}

/// What is answered to what.
///
/// The first route whose path a request's path holds answers it, each of its answers in turn and the last for
/// ever. A request no route's path is in is answered 404, saying so.
#[derive(Debug, Default)]
pub struct Script {
    routes: Vec<Route>,
    /// Everything that was asked, in the order it was.
    asked: Vec<Asked>,
    /// The size the last request said, for the picture fetched from an address it gave.
    size_asked: Option<(i32, i32)>,
}

impl Script {
    /// A script with nothing in it.
    pub fn new() -> Self {
        Self::default()
    }

    /// Everything that was asked, in the order it was.
    pub fn asked(&self) -> Vec<Asked> {
        self.asked.clone()
    }

    /// What was asked of the paths holding `path`, in order.
    pub fn asked_at(&self, path: &str) -> Vec<Asked> {
        self.asked
            .iter()
            .filter(|asked| asked.path.contains(path))
            .cloned()
            .collect()
    }

    /// The bodies asked of the paths holding `path`, as JSON.
    pub fn bodies_at(&self, path: &str) -> Vec<Value> {
        self.asked_at(path)
            .into_iter()
            .filter_map(|asked| asked.json())
            .collect()
    }

    /// `replies` to any path holding `path`.
    pub fn at(mut self, path: &str, replies: Vec<Reply>) -> Self {
        self.with(path, replies);
        self
    }

    /// The same, to a script already handed about; an earlier route still answers first.
    pub fn with(&mut self, path: &str, replies: Vec<Reply>) -> &mut Self {
        self.routes.push(Route {
            path: path.to_owned(),
            replies: replies.into(),
        });
        self
    }

    /// The reply to `asked`, keeping what was asked.
    pub fn answer(&mut self, asked: Asked) -> Reply {
        // The services say it at the top of the request, Bailian among its parameters.
        let said = asked.json().and_then(|body| {
            body["size"].as_str().or_else(|| body["parameters"]["size"].as_str()).and_then(size_of)
        });
        if said.is_some() {
            self.size_asked = said;
        }
        let reply = match self.routes.iter_mut().find(|route| asked.path.contains(&route.path)) {
            Some(route) if route.replies.len() > 1 => route.replies.pop_front().expect("one still to come"),
            Some(route) => route.replies.front().cloned().expect("an answer for ever"),
            None => Reply::Json(
                404,
                serde_json::json!({
                    "error": {
                        "code": "NothingScripted",
                        "message": format!("nothing is scripted for {}", asked.path)
                    }
                }),
            ),
        };
        self.asked.push(asked);
        Self::settled(reply, said.or(self.size_asked))
    }

    /// The reply with every picture asked for as large as was said made one of bytes, through what it holds.
    fn settled(reply: Reply, said: Option<(i32, i32)>) -> Reply {
        match reply {
            Reply::Asked(colour) => Reply::flat(said.map_or(64, |size| size.0), said.map_or(64, |size| size.1), colour),
            Reply::Hold(wait, after) => Reply::Hold(wait, Box::new(Self::settled(*after, said))),
            reply => reply,
        }
    }
}

impl Reply {
    /// The reply as the bytes of a picture, when it is one.
    pub(crate) fn picture(self) -> Vec<u8> {
        match self {
            Reply::Bytes(200, "image/png", body) => body,
            _ => Vec::new(),
        }
    }
}

/// The path of `url`: what follows the host, with the `?` and the rest.
pub fn path_of(url: &str) -> String {
    let after = url.split("://").nth(1).unwrap_or(url);
    let (_, path) = after.split_once('/').unwrap_or((after, ""));
    format!("/{path}")
}

/// The network as a script says it is, with nothing sent anywhere. What is asked is kept in the script, in the
/// order it was asked.
#[derive(Clone, Debug, Default)]
pub struct Scripted {
    script: Arc<std::sync::Mutex<Script>>,
}

impl Scripted {
    /// One answering from `script`.
    pub fn new(script: Script) -> Self {
        Self::shared(Arc::new(std::sync::Mutex::new(script)))
    }

    /// One answering from the script others hold too, so that answers can be added to it and its asks read.
    pub fn shared(script: Arc<std::sync::Mutex<Script>>) -> Self {
        Self { script }
    }

    /// Adds answers to the script it answers from.
    pub fn with(&self, path: &str, replies: Vec<Reply>) -> &Self {
        self.script
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .with(path, replies);
        self
    }

    /// The script, to ask what was asked of it.
    fn script(&self) -> std::sync::MutexGuard<'_, Script> {
        self.script.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Everything that was asked, in the order it was.
    pub fn asked(&self) -> Vec<Asked> {
        self.script().asked()
    }

    /// What was asked of the paths holding `path`, in order.
    pub fn asked_at(&self, path: &str) -> Vec<Asked> {
        self.script().asked_at(path)
    }

    /// The bodies asked of the paths holding `path`, as JSON.
    pub fn bodies_at(&self, path: &str) -> Vec<Value> {
        self.script().bodies_at(path)
    }

    /// One answer, as the network would give it: held for as long as the script says, and if that is longer than
    /// the one asking waits, nothing comes in time.
    fn serve(&self, reply: &Reply, timeout: Duration) -> Result<Answer, Unreached> {
        match reply {
            Reply::Json(status, body) => Ok(Answer {
                status: *status,
                body: serde_json::to_vec(body).expect("JSON as bytes"),
                request_id: Some("fake-in-memory".to_owned()),
            }),
            Reply::Bytes(status, _, body) => Ok(Answer {
                status: *status,
                body: body.clone(),
                request_id: Some("fake-in-memory".to_owned()),
            }),
            Reply::Hold(wait, after) => {
                if *wait >= timeout {
                    return Err(Unreached::late(format!(
                        "nothing came in the {} s waited",
                        timeout.as_secs_f64()
                    )));
                }
                std::thread::sleep(*wait);
                self.serve(after, timeout - *wait)
            }
            // Never this far: the script makes it a picture, as large as was asked, before the reply leaves it.
            Reply::Asked(colour) => self.serve(&Reply::flat(64, 64, *colour), timeout),
            Reply::HangUp => Err(Unreached::network("the connection was closed without an answer")),
        }
    }

    /// Answers `asked` from the script, and keeps it.
    fn take(&self, asked: Asked, timeout: Duration) -> Result<Answer, Unreached> {
        let reply = self.script().answer(asked);
        self.serve(&reply, timeout)
    }
}

impl Wire for Scripted {
    fn post(&self, url: &str, key: &str, body: &[u8], timeout: Duration) -> Result<Answer, Unreached> {
        self.take(
            Asked {
                method: "POST".to_owned(),
                path: path_of(url),
                headers: vec![("authorization".to_owned(), format!("Bearer {key}"))],
                body: body.to_vec(),
            },
            timeout,
        )
    }

    fn get(&self, url: &str, timeout: Duration) -> Result<Vec<u8>, Unreached> {
        let answer = self.take(
            Asked {
                method: "GET".to_owned(),
                path: path_of(url),
                headers: Vec::new(),
                body: Vec::new(),
            },
            timeout,
        )?;
        match answer.status {
            200 => Ok(answer.body),
            status => Err(Unreached::network(format!("the picture was not there: {status}"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use sprite_core::SheetImage;
    use std::time::Duration;

    use super::{Reply, Script, Scripted, path_of};
    use crate::http::Wire;

    const SOON: Duration = Duration::from_secs(1);

    #[test]
    fn the_path_of_an_address_is_what_follows_the_host() {
        assert_eq!(
            path_of("https://ark.cn-beijing.volces.com/api/v3/images/generations"),
            "/api/v3/images/generations"
        );
        assert_eq!(path_of("http://127.0.0.1:8123/images/edits"), "/images/edits");
        assert_eq!(path_of("https://x.example/a/b.png?X-Amz=1&y=2"), "/a/b.png?X-Amz=1&y=2");
        assert_eq!(path_of("https://x.example"), "/");
        assert_eq!(
            path_of("no-scheme.example/a"),
            "/a",
            "cut at its first slash, address or no"
        );
    }

    #[test]
    fn a_script_answers_in_order_the_last_for_ever_and_nothing_where_nothing_is_scripted() {
        let wire = Scripted::new(Script::new().at(
            "/images/generations",
            vec![Reply::ok(json!({"n": 1})), Reply::refused(429, "TooMany", "later")],
        ));
        wire.with("/picture/", vec![Reply::flat(2, 3, [1, 2, 3, 255])]);
        let post = |path: &str| {
            wire.post(&format!("http://127.0.0.1{path}"), "sk-test", b"{}", SOON)
                .expect("an answer")
        };
        assert_eq!(post("/v1/images/generations").status, 200);
        assert_eq!(post("/v1/images/generations").status, 429);
        assert_eq!(post("/v1/images/generations").status, 429, "the last answers for ever");
        // A path nothing is scripted for is said so.
        let answer = post("/v1/nowhere");
        assert_eq!(
            (answer.status, answer.request_id.as_deref()),
            (404, Some("fake-in-memory"))
        );
        assert!(String::from_utf8_lossy(&answer.body).contains("NothingScripted"));
        // What was asked is kept, with what it held.
        let asked = wire.asked();
        assert_eq!(asked.len(), 4);
        assert_eq!(
            (asked[0].method.as_str(), asked[0].header("authorization")),
            ("POST", Some("Bearer sk-test"))
        );
        assert_eq!(wire.asked_at("/generations").len(), 3);
        assert_eq!(wire.bodies_at("/generations")[0], json!({}));
        // A picture asked for comes back as it was scripted, and no key goes with its address.
        let bytes = wire.get("http://127.0.0.1/picture/1.png", SOON).expect("the picture");
        assert!(bytes.starts_with(&[0x89, b'P', b'N', b'G']));
        let last = wire.asked().pop().expect("asked");
        assert_eq!((last.method.as_str(), last.headers.len()), ("GET", 0));
    }

    #[test]
    fn a_hold_longer_than_the_wait_is_nothing_in_time_and_a_short_one_is_an_answer_after_it() {
        let wire = Scripted::new(
            Script::new()
                .at(
                    "/slow",
                    vec![Reply::Hold(
                        Duration::from_millis(300),
                        Box::new(Reply::ok(json!({"late": true}))),
                    )],
                )
                .at("/gone", vec![Reply::HangUp]),
        );
        let error = wire
            .post("http://127.0.0.1/slow", "k", b"", Duration::from_millis(50))
            .expect_err("too long a hold");
        assert!(error.timed_out, "{error:?}");
        let answer = wire
            .post("http://127.0.0.1/slow", "k", b"", Duration::from_secs(2))
            .expect("in time");
        assert_eq!(answer.status, 200);
        let error = wire.post("http://127.0.0.1/gone", "k", b"", SOON).expect_err("hung up");
        assert!(!error.timed_out, "{error:?}");
        // A picture's address that answers anything but 200 is not a picture.
        let wire = Scripted::new(Script::new().at("/picture", vec![Reply::Json(403, json!({"message": "expired"}))]));
        assert!(wire.get("http://127.0.0.1/picture/9", SOON).is_err());
    }

    #[test]
    fn a_picture_as_asked_comes_as_large_as_the_request_said_whichever_way_it_wrote_it() {
        let wire = Scripted::new(
            Script::new()
                .at("/asked", vec![Reply::ok(json!({}))])
                .at("/held", vec![Reply::Hold(Duration::from_millis(10), Box::new(Reply::as_asked([9, 8, 7, 255])))])
                .at("/tos/", vec![Reply::as_asked([9, 8, 7, 255])]),
        );
        let post = |path: &str, body: &str| {
            wire.post(&format!("http://127.0.0.1{path}"), "k", body.as_bytes(), SOON)
                .expect("an answer")
        };
        let fetched = |path: &str| {
            SheetImage::from_png(&wire.get(&format!("http://127.0.0.1{path}"), SOON).expect("the picture"))
                .expect("a PNG")
        };
        let size = |image: &SheetImage| ((image.w, image.h), image.pixel(0, 0));
        // Nothing has said a size yet: sixty-four each way.
        assert_eq!(size(&fetched("/tos/first.png")), ((64, 64), Some([9, 8, 7, 255])));
        // The Ark writes a size with a letter between at the top of its request, Bailian a star among its
        // parameters; the picture fetched after either comes as large as that.
        post("/asked", r#"{"size": "864x1152"}"#);
        assert_eq!(size(&fetched("/tos/one.png")).0, (864, 1152));
        post("/asked", r#"{"parameters": {"size": "768*1376"}}"#);
        assert_eq!(size(&fetched("/tos/two.png")).0, (768, 1376));
        // A request that says no size leaves the last one standing, and one that says nonsense too.
        post("/asked", "{}");
        assert_eq!(size(&fetched("/tos/three.png")).0, (768, 1376));
        post("/asked", r#"{"size": "big"}"#);
        assert_eq!(size(&fetched("/tos/four.png")).0, (768, 1376));
        // Held back, the picture is as large as the request that was answered said.
        post("/held", r#"{"size": "12x34"}"#);
        assert_eq!(size(&fetched("/tos/five.png")).0, (12, 34));
        // A size with a side of nothing is no size.
        post("/asked", r#"{"size": "0x10"}"#);
        assert_eq!(size(&fetched("/tos/six.png")).0, (12, 34));
    }
}
