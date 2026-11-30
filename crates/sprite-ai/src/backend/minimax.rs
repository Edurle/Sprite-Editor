//! MiniMax, and its image models.
//!
//! One address makes a picture from words and another changes one that is shown; what tells them apart is
//! whether pictures are shown. The words are always rewritten by the service, and what it made of them comes back
//! with the pictures, in base64. A picture may be refused on its own while the others come, and the answer then
//! says so picture by picture.

use std::{sync::Arc, time::Instant};

use anyhow::Result;
use serde_json::{Value, json};

use super::{
    Backend, Sent,
    online::{self, Fetched, Got, Online},
};
use crate::{Cancel, Event, Kind, Outcome, catalog::Provider};

/// Where pictures are made from words, and where they are changed from ones shown.
const GENERATIONS: &str = "/images/generations";
const EDITS: &str = "/images/edits";

/// The service, asked over a [`Wire`](crate::http::Wire).
pub struct Minimax {
    online: Online,
}

impl Minimax {
    /// Asking `provider` with `key` over `wire`.
    pub fn new(provider: Provider, key: String, wire: Arc<dyn crate::http::Wire>) -> Result<Self> {
        Ok(Self {
            online: Online::new(provider, key, wire)?,
        })
    }

    /// Where `sent` is asked and the request as it goes. How many at once is said when more than one is asked
    /// for.
    pub fn body(&self, sent: &Sent) -> Result<(&'static str, Value)> {
        let shown = online::shown(sent);
        let (w, h) = sent.size;
        let mut body = json!({
            "model": sent.model.called(),
            "prompt": sent.prompt,
            "size": format!("{w}x{h}"),
            "output_format": "png",
            "response_format": "b64_json",
            "aigc_watermark": false,
        });
        let asked = if shown.is_empty() {
            GENERATIONS
        } else {
            let pictures = shown
                .iter()
                .map(|image| Ok(json!({ "image_url": online::data_url(&image.png()?) })));
            body["images"] = Value::Array(pictures.collect::<Result<Vec<_>>>()?);
            EDITS
        };
        if sent.count > 1 {
            body["n"] = sent.count.into();
        }
        for (name, value) in online::declared(sent) {
            body[name] = value;
        }
        online::extra(&self.online.provider, &mut body);
        Ok((asked, body))
    }

    /// The answer read, a picture at a time: those that came, the words the service made of the prompt, and
    /// those refused, with what was said of them.
    fn read(&self, value: &Value, mark: Option<String>, sink: &mut dyn FnMut(Event), cancel: &Cancel) -> Result<Got> {
        let said = self.online.kept(value.to_string().as_bytes());
        let nothing = |failure: Option<crate::events::Failure>| {
            Got::Failed(failure.unwrap_or_else(|| {
                self.online.blamed(
                    Kind::Server,
                    "no picture in the answer".to_owned(),
                    said.clone(),
                    mark.clone(),
                )
            }))
        };
        let Some(items) = value["data"].as_array().filter(|items| !items.is_empty()) else {
            return Ok(nothing(None));
        };
        let mut pictures = Vec::new();
        let mut notes = Vec::new();
        let mut refused: Vec<(String, String)> = Vec::new();
        for item in items {
            if let Some(error) = item.get("error").filter(|error| !error.is_null()) {
                let error = online::read(&serde_json::to_vec(error)?);
                refused.push((
                    error.code.unwrap_or_default(),
                    error.message.unwrap_or_else(|| "it said nothing of why".to_owned()),
                ));
                continue;
            }
            let came = if let Some(encoded) = item["b64_json"].as_str() {
                match online::picture_in_base64(encoded) {
                    Some(picture) => Fetched::One(picture),
                    None => Fetched::Failed(self.online.blamed(
                        Kind::Server,
                        "a picture in the answer cannot be read".to_owned(),
                        String::new(),
                        mark.clone(),
                    )),
                }
            } else if let Some(address) = item["url"].as_str() {
                self.online.one(address, sink, cancel)?
            } else {
                continue;
            };
            match came {
                Fetched::One(picture) => pictures.push(picture),
                Fetched::Stopped => return Ok(Got::Stopped),
                Fetched::Failed(failure) => return Ok(Got::Failed(failure)),
            }
            if let Some(revised) = item["revised_prompt"]
                .as_str()
                .filter(|revised| !revised.trim().is_empty())
            {
                notes.push(format!("the service rewrote the prompt: {revised}"));
            }
        }
        if pictures.is_empty() {
            // An answer that took the request and refused what it made of it: said of as 422, which is how the
            // service refuses a picture, and judged by its own words.
            let failure = refused.first().map(|(code, message)| {
                self.online.blamed(
                    online::kind_of(422, code, message),
                    format!("no picture came: {code} {message}"),
                    said.clone(),
                    mark.clone(),
                )
            });
            return Ok(nothing(failure));
        }
        if !refused.is_empty() {
            let each: Vec<String> = refused
                .iter()
                .map(|(code, message)| format!("{code} {message}"))
                .collect();
            notes.push(format!(
                "{} of the pictures were refused: {}",
                refused.len(),
                each.join("; ")
            ));
        }
        Ok(Got::Pictures(pictures, notes))
    }
}

impl Backend for Minimax {
    fn name(&self) -> &'static str {
        "minimax"
    }

    fn send(&self, sent: &Sent, sink: &mut dyn FnMut(Event), cancel: Cancel) -> Result<Outcome> {
        let started = Instant::now();
        let (asked, body) = self.body(sent)?;
        let Some(came) = self.online.ask(asked, &body, sink, &cancel)? else {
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
    use std::sync::Arc;

    use serde_json::json;

    use super::{EDITS, GENERATIONS, Minimax};
    use crate::{
        Cancel, Input, Kind, Stage, Task,
        backend::{Backend, Sent},
        fake::{Reply, Script, Scripted},
        testkit::{self, BLUE, GREEN, KEYS, carried, catalog, failed, handed, notes, pictures, provider, sent, stages},
    };

    /// The service answering from a script, with the job it is asked.
    fn standing(task: Task) -> (Minimax, Sent, Scripted) {
        let catalog = catalog(Vec::new(), &KEYS);
        let sent = sent(&catalog, "minimax-h3", task);
        let scripted = Scripted::new(Script::new());
        let minimax =
            Minimax::new(provider("minimax"), "sk-test".to_owned(), Arc::new(scripted.clone())).expect("the backend");
        (minimax, sent, scripted)
    }

    /// An answer holding these pictures, with the words the service made of the prompt.
    fn answered(items: serde_json::Value) -> Reply {
        Reply::ok(json!({ "created": 1, "data": items, "request_id": "mm-7" }))
    }

    #[test]
    fn from_words_it_is_asked_at_one_address_and_to_change_a_picture_at_another() {
        let (minimax, mut sent, _) = standing(Task::Generate);
        sent.count = 2;
        let (asked, body) = minimax.body(&sent).expect("the request");
        assert_eq!(asked, GENERATIONS);
        assert_eq!(
            body,
            json!({
                "model": "MiniMax-H3-Image",
                "prompt": "a blue slime",
                "size": "1280x960",
                "output_format": "png",
                "response_format": "b64_json",
                "aigc_watermark": false,
                "n": 2,
            }),
            "no seed taken, and how many said only when more than one"
        );
        sent.images = vec![
            Input::Reference(testkit::flat(8, 8, BLUE)),
            Input::Base(testkit::flat(4, 6, GREEN)),
        ];
        sent.count = 1;
        let (asked, body) = minimax.body(&sent).expect("the request");
        assert_eq!(asked, EDITS);
        assert_eq!(
            body["images"],
            json!([{ "image_url": carried(&testkit::flat(8, 8, BLUE)) }, { "image_url": carried(&testkit::flat(4, 6, GREEN)) }])
        );
        assert!(body.get("n").is_none());
    }

    #[test]
    fn what_comes_back_is_read_out_of_base64_with_the_words_it_made_of_the_prompt() {
        let (minimax, sent, scripted) = standing(Task::Generate);
        let picture = testkit::flat(1280, 960, BLUE);
        scripted.with(GENERATIONS, vec![answered(json!([
            {"b64_json": handed(&picture), "size": "1280x960", "revised_prompt": "A blue slime, pixel art, <Subject 1>."}
        ]))]);
        let mut events = Vec::new();
        let outcome = minimax
            .send(&sent, &mut |event| events.push(event), Cancel::default())
            .expect("the run itself went");
        assert_eq!(pictures(&outcome)[0].image, picture);
        assert_eq!(
            pictures(&outcome)[0].png,
            picture.png().expect("a PNG"),
            "the bytes as they came"
        );
        assert_eq!(
            notes(&outcome),
            ["the service rewrote the prompt: A blue slime, pixel art, <Subject 1>."]
        );
        assert_eq!(
            stages(&events),
            [Stage::Working],
            "nothing to fetch: the picture is in the answer"
        );
        assert_eq!(scripted.asked()[0].header("authorization"), Some("Bearer sk-test"));
    }

    #[test]
    fn a_picture_refused_on_its_own_does_not_take_the_others_with_it() {
        let (minimax, sent, scripted) = standing(Task::Generate);
        scripted.with(
            GENERATIONS,
            vec![
                answered(json!([
                    {"b64_json": handed(&testkit::flat(1280, 960, BLUE))},
                    {"error": {"code": "invalid_params", "message": "the second was refused"}}
                ])),
                answered(json!([
                    {"error": {"code": "content_filter", "message": "content involves sensitive information"}},
                    {"error": {"code": "content_filter", "message": "content involves sensitive information"}}
                ])),
                answered(json!([{"error": {"code": "1031", "message": "rate limited, try later"}}])),
                answered(json!([{"size": "1280x960"}])),
            ],
        );
        let run = || {
            minimax
                .send(&sent, &mut |_| {}, Cancel::default())
                .expect("the run itself went")
        };
        // One came and one was refused: the one, and what was said of the other.
        let outcome = run();
        assert_eq!(pictures(&outcome).len(), 1);
        assert_eq!(
            notes(&outcome),
            ["1 of the pictures were refused: invalid_params the second was refused"]
        );
        // All refused by the review, and all refused for another reason, and nothing in them.
        let all = failed(&run());
        assert_eq!(all.kind, Kind::Refused);
        assert_eq!(
            all.message,
            "no picture came: content_filter content involves sensitive information"
        );
        assert!(
            all.raw.contains("content_filter") && all.request_id.is_some(),
            "{all:?}"
        );
        assert_eq!(failed(&run()).kind, Kind::Invalid);
        // A picture that is neither given nor refused is nothing in the answer.
        assert_eq!(failed(&run()).message, "no picture in the answer");
        assert_eq!(scripted.asked_at(GENERATIONS).len(), 4);
    }

    #[test]
    fn a_picture_at_an_address_is_fetched_and_one_that_is_no_picture_is_the_service_s_fault() {
        let (minimax, sent, scripted) = standing(Task::Generate);
        scripted.with("/mm/", vec![Reply::flat(1280, 960, GREEN)]).with(
            GENERATIONS,
            vec![
                answered(json!([{"url": "http://127.0.0.1/mm/one.png"}])),
                answered(json!([{"b64_json": "bm90IGEgcGljdHVyZQ=="}])),
            ],
        );
        let run = || {
            minimax
                .send(&sent, &mut |_| {}, Cancel::default())
                .expect("the run itself went")
        };
        assert_eq!(pictures(&run())[0].image.pixel(0, 0), Some(GREEN));
        assert_eq!(
            scripted.asked()[1].headers.len(),
            0,
            "no key with the picture's address"
        );
        let failure = failed(&run());
        assert_eq!(failure.kind, Kind::Server);
        assert_eq!(failure.message, "a picture in the answer cannot be read");
    }
}
