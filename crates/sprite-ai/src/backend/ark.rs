//! The Ark, Volcano Engine's, and the Seedream models on it.
//!
//! One address answers for making a picture, for changing one and for splitting one into layers: what tells them
//! apart is what is asked. The size is written `宽x高`, with an x. A clear background is asked for by a parameter.
//! With the split asked for, the service leaves the size to itself and will have nothing said of the background,
//! and answers with a layer to a picture: each larger than the box it lies in, with the box given in thousandths
//! of the whole picture.

use std::{sync::Arc, time::Instant};

use anyhow::Result;
use serde_json::{Value, json};
use sprite_core::{
    SheetImage,
    pixelate::{self, Resample},
    rect::Rect,
};

use super::{
    Backend, Sent,
    online::{self, Fetched, Got, Online},
};
use crate::{Cancel, Event, Kind, LayerPiece, Outcome, Picture, catalog::Provider, job::Task};

/// Where pictures are made, changed and split.
const ASKED: &str = "/images/generations";

/// The service, asked over a [`Wire`](crate::http::Wire).
pub struct Ark {
    online: Online,
}

impl Ark {
    /// Asking `provider` with `key` over `wire`.
    pub fn new(provider: Provider, key: String, wire: Arc<dyn crate::http::Wire>) -> Result<Self> {
        Ok(Self {
            online: Online::new(provider, key, wire)?,
        })
    }

    /// The request for `sent` as it goes. How many layers at most is said when the job says more than one and
    /// the model takes the say.
    pub fn body(&self, sent: &Sent) -> Result<Value> {
        let shown = online::shown(sent);
        let mut body = json!({ "model": sent.model.called(), "prompt": sent.prompt });
        if shown.len() == 1 {
            body["image"] = json!(online::data_url(&shown[0].png()?));
        } else if !shown.is_empty() {
            let pictures = shown.iter().map(|image| Ok(json!(online::data_url(&image.png()?))));
            body["image"] = Value::Array(pictures.collect::<Result<Vec<_>>>()?);
        }
        let (w, h) = sent.size;
        if sent.task == Task::Decompose {
            body["size"] = json!("auto");
            body["layer_decomposition"] = json!(true);
            if let Some(split) = &sent.model.decompose
                && sent.count > 1
                && split.max_images.1 > 0
            {
                let most = sent.count.clamp(split.max_images.0.max(1), split.max_images.1);
                body["layer_decomposition_options"] = json!({ "max_images": most });
            }
        } else {
            body["size"] = json!(format!("{w}x{h}"));
            if sent.transparent {
                body["background"] = json!("transparent");
            }
        }
        body["output_format"] = json!("png");
        body["response_format"] = json!("url");
        body["watermark"] = json!(false);
        for (name, value) in online::declared(sent) {
            body[name] = value;
        }
        online::extra(&self.online.provider, &mut body);
        Ok(body)
    }

    /// The answer read: the pictures fetched, or the layers fetched and each put where it belongs.
    fn read(
        &self,
        value: &Value,
        mark: Option<String>,
        sent: &Sent,
        sink: &mut dyn FnMut(Event),
        cancel: &Cancel,
    ) -> Result<Got> {
        let said = self.online.kept(value.to_string().as_bytes());
        let Some(items) = value["data"].as_array().filter(|items| !items.is_empty()) else {
            return Ok(Got::Failed(self.online.blamed(
                Kind::Server,
                "no picture in the answer".to_owned(),
                said,
                mark,
            )));
        };
        if sent.task == Task::Decompose {
            return self.layers(items, mark, sent, sink, cancel);
        }
        let mut pictures = Vec::new();
        for item in items {
            let Some(address) = item["url"].as_str() else {
                continue;
            };
            match self.online.one(address, sink, cancel)? {
                Fetched::One(picture) => pictures.push(picture),
                Fetched::Stopped => return Ok(Got::Stopped),
                Fetched::Failed(failure) => return Ok(Got::Failed(failure)),
            }
        }
        if pictures.is_empty() {
            return Ok(Got::Failed(self.online.blamed(
                Kind::Server,
                "no picture in the answer".to_owned(),
                said,
                mark,
            )));
        }
        Ok(Got::Pictures(pictures, Vec::new()))
    }

    /// The layers of the split, each fetched and laid on the whole picture where the service said it lies; the
    /// one with no box said is the whole of it, the picture with every layer taken out.
    fn layers(
        &self,
        items: &[Value],
        mark: Option<String>,
        sent: &Sent,
        sink: &mut dyn FnMut(Event),
        cancel: &Cancel,
    ) -> Result<Got> {
        let mut layers: Vec<LayerPiece> = Vec::new();
        for (at, item) in items.iter().enumerate() {
            let Some(address) = item["url"].as_str() else {
                continue;
            };
            let picture = match self.online.one(address, sink, cancel)? {
                Fetched::One(picture) => picture,
                Fetched::Stopped => return Ok(Got::Stopped),
                Fetched::Failed(failure) => return Ok(Got::Failed(failure)),
            };
            let z = u32::try_from(item["z_index"].as_u64().unwrap_or(at as u64)).unwrap_or(u32::MAX);
            let told = thousandths(item).map(|box_| scaled(box_, sent.size));
            let image = match told {
                Some(told) => placed(&picture.image, told, sent.size),
                None if (picture.image.w, picture.image.h) == sent.size => picture.image.clone(),
                None => pixelate::resized(&picture.image, sent.size.0, sent.size.1, Resample::Area),
            };
            layers.push(LayerPiece {
                picture: Picture {
                    png: picture.png,
                    image,
                },
                z,
                name: item["name"].as_str().map(str::to_owned),
                description: item["description"].as_str().map(str::to_owned),
                told,
            });
            sink(Event::Piece {
                at: layers.len() - 1,
                piece: layers[layers.len() - 1].clone(),
            });
        }
        if layers.is_empty() {
            return Ok(Got::Failed(self.online.blamed(
                Kind::Server,
                "no layer in the answer".to_owned(),
                self.online.kept(value_of(items).as_bytes()),
                mark,
            )));
        }
        layers.sort_by_key(|layer| layer.z);
        Ok(Got::Layers(layers))
    }
}

impl Backend for Ark {
    fn name(&self) -> &'static str {
        "ark"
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
        Ok(self.read(&value, mark, sent, sink, &cancel)?.into_outcome(started))
    }
}

/// The box the service said a layer lies in, in thousandths of the picture: from the left, the top, the right
/// and the bottom.
fn thousandths(item: &Value) -> Option<[i32; 4]> {
    let said = item["bounding_box"]["normalized"].as_array()?;
    let mut sides = [0; 4];
    for (side, value) in sides.iter_mut().zip(said) {
        *side = i32::try_from(value.as_i64()?).ok()?;
    }
    Some(sides)
}

/// A box in thousandths of a picture of `size`, in its pixels.
fn scaled([left, top, right, bottom]: [i32; 4], (w, h): (i32, i32)) -> Rect {
    let in_pixels = |side: i32, whole: i32| (i64::from(side) * i64::from(whole) / 1000) as i32;
    Rect::from_corners(
        in_pixels(left, w),
        in_pixels(top, h),
        in_pixels(right, w),
        in_pixels(bottom, h),
    )
}

/// `image` scaled into `told`, on a clear picture of `size`.
fn placed(image: &SheetImage, told: Rect, size: (i32, i32)) -> SheetImage {
    let mut canvas = SheetImage::new(size.0, size.1);
    let told = told.clip_to(Rect::new(0, 0, size.0, size.1));
    if image.w < 1 || image.h < 1 || told.is_empty() {
        return canvas;
    }
    let fitted = pixelate::resized(image, told.w, told.h, Resample::Area);
    let row = told.w as usize * 4;
    for line in 0..told.h as usize {
        let from = line * row;
        let to = ((told.y as usize + line) * size.0 as usize + told.x as usize) * 4;
        canvas.bgra[to..to + row].copy_from_slice(&fitted.bgra[from..from + row]);
    }
    canvas
}

/// The answer as text, for saying of when nothing can be made of it.
fn value_of(items: &[Value]) -> String {
    Value::Array(items.to_vec()).to_string()
}

#[cfg(test)]
mod tests {
    use std::{sync::Arc, time::Duration};

    use serde_json::json;
    use sprite_core::{SheetImage, rect::Rect};

    use super::{ASKED, Ark};
    use crate::{
        Cancel, Event, Input, Kind, Outcome, Stage, Task,
        backend::{Backend, Sent},
        fake::{Reply, Script, Scripted},
        testkit::{
            self, BLUE, GREEN, KEYS, PAPER, RED, carried, catalog, failed, layers, notes, pictures, provider, sent,
            stages, stop_later,
        },
    };

    /// The service answering from a script, with the job it is asked.
    fn standing(id: &str, task: Task) -> (Ark, Sent, Scripted) {
        let catalog = catalog(Vec::new(), &KEYS);
        let sent = sent(&catalog, id, task);
        let scripted = Scripted::new(Script::new());
        let ark = Ark::new(provider("ark"), "sk-test".to_owned(), Arc::new(scripted.clone())).expect("the backend");
        (ark, sent, scripted)
    }

    #[test]
    fn the_request_is_as_the_probes_sent_them() {
        let (ark, mut sent, _) = standing("seedream-5.5", Task::Edit);
        let base = testkit::varied(1280, 960);
        sent.images = vec![Input::Base(base.clone())];
        let plain = json!({
            "model": "doubao-seedream-5-5-261028",
            "prompt": "a blue slime",
            "image": carried(&base),
            "size": "1280x960",
            "output_format": "png",
            "response_format": "url",
            "watermark": false,
        });
        assert_eq!(
            ark.body(&sent).expect("the request"),
            plain,
            "the size with an x, and no seed taken"
        );
        // A clear background is a word in the request.
        sent.transparent = true;
        let clear = ark.body(&sent).expect("the request");
        assert_eq!(clear["background"], "transparent");
        sent.transparent = false;
        // From words alone no picture goes; more than one go as a list.
        sent.images.clear();
        assert!(ark.body(&sent).expect("the request").get("image").is_none());
        sent.images = vec![Input::Reference(testkit::flat(8, 8, BLUE)), Input::Base(base.clone())];
        assert_eq!(
            ark.body(&sent).expect("the request")["image"],
            json!([carried(&testkit::flat(8, 8, BLUE)), carried(&base)])
        );
    }

    #[test]
    fn the_split_is_asked_for_with_its_size_left_to_the_service_and_how_many_layers_at_most() {
        let (ark, mut sent, _) = standing("seedream-5.5", Task::Decompose);
        sent.transparent = true;
        let body = ark.body(&sent).expect("the request");
        assert_eq!(
            body,
            json!({
                "model": "doubao-seedream-5-5-261028",
                "prompt": "a blue slime",
                "image": carried(&sent.images[0].image()),
                "size": "auto",
                "layer_decomposition": true,
                "output_format": "png",
                "response_format": "url",
                "watermark": false,
            }),
            "nothing of the background, and nothing of layers until more than one is asked for"
        );
        // How many at most, as asked and as the model takes it.
        for (count, most) in [(2, 2), (20, 20), (500, 100)] {
            sent.count = count;
            assert_eq!(
                ark.body(&sent).expect("the request")["layer_decomposition_options"]["max_images"],
                most
            );
        }
        // The 5.0 models take no such say.
        let (ark, mut sent, _) = standing("seedream-5.0-pro", Task::Decompose);
        sent.count = 20;
        let body = ark.body(&sent).expect("the request");
        assert!(body.get("layer_decomposition_options").is_none());
        assert_eq!(
            (body["size"].clone(), body["layer_decomposition"].clone()),
            (json!("auto"), json!(true))
        );
    }

    #[test]
    fn what_comes_back_is_fetched_and_nothing_is_said_of_it() {
        let (ark, sent, scripted) = standing("seedream-5.5", Task::Generate);
        scripted
            .with("/tos/", vec![Reply::flat(1280, 960, BLUE)])
            .with(ASKED, vec![Reply::ok(json!({"model": "doubao-seedream-5-5-261028", "created": 1, "data": [
                {"url": "https://127.0.0.1/tos/Image/one.png?X-Tos-Algorithm=TOS4", "size": "1280x960", "output_format": "png"}
            ], "usage": {"generated_images": 1}}))]);
        let mut events = Vec::new();
        let outcome = ark
            .send(&sent, &mut |event| events.push(event), Cancel::default())
            .expect("the run itself went");
        assert_eq!(pictures(&outcome)[0].image.pixel(0, 0), Some(BLUE));
        assert!(notes(&outcome).is_empty());
        assert_eq!(stages(&events), [Stage::Working, Stage::Downloading]);
        // The picture was asked for by its whole signed address, and with no key.
        let asked = scripted.asked();
        assert_eq!(asked[1].path, "/tos/Image/one.png?X-Tos-Algorithm=TOS4");
        assert!(asked[1].headers.is_empty());
        assert_eq!(asked[0].header("authorization"), Some("Bearer sk-test"));
    }

    #[test]
    fn the_split_comes_back_as_layers_laid_where_the_service_said_they_lie() {
        let (ark, sent, scripted) = standing("seedream-5.5", Task::Decompose);
        // The layers as the service gives them: each larger than its box, and the box in thousandths.
        scripted
            .with("/layers/base.png", vec![Reply::flat(1280, 960, PAPER)])
            .with("/layers/staff.png", vec![Reply::flat(1000, 1600, RED)])
            .with("/layers/head.png", vec![Reply::flat(400, 300, GREEN)])
            .with(ASKED, vec![Reply::ok(json!({"data": [
                {"url": "http://127.0.0.1/layers/head.png", "size": "400x300", "z_index": 2,
                 "bounding_box": {"absolute": [640, 0, 1280, 480], "normalized": [500, 0, 1000, 500]},
                 "name": "头", "description": "头部"},
                {"url": "http://127.0.0.1/layers/base.png", "size": "1280x960", "z_index": 0, "background": "opaque"},
                {"url": "http://127.0.0.1/layers/staff.png", "size": "1000x1600", "z_index": 1,
                 "bounding_box": {"absolute": [0, 240, 320, 720], "normalized": [0, 250, 250, 750]},
                 "name": "法杖", "description": "the staff"}
            ]}))]);
        let mut events = Vec::new();
        let outcome = ark
            .send(&sent, &mut |event| events.push(event), Cancel::default())
            .expect("the run itself went");
        assert!(pictures(&outcome).is_empty(), "the split gives layers and no picture");
        let came = layers(&outcome);
        assert_eq!(
            came.iter().map(|layer| layer.z).collect::<Vec<_>>(),
            [0, 1, 2],
            "by the order they stack in"
        );
        // The base: the whole picture as it came, with no box said.
        assert_eq!((came[0].picture.image.w, came[0].picture.image.h), (1280, 960));
        assert!(came[0].told.is_none() && came[0].name.is_none());
        // The staff: scaled into its box on a clear picture of the size sent, its bytes as they came.
        let staff = &came[1];
        assert_eq!(staff.told, Some(Rect::from_corners(0, 240, 320, 720)));
        assert_eq!(staff.name.as_deref(), Some("法杖"));
        assert_eq!(staff.description.as_deref(), Some("the staff"));
        assert_eq!((staff.picture.image.w, staff.picture.image.h), (1280, 960));
        assert_eq!(staff.picture.image.pixel(100, 300), Some(RED));
        assert_eq!(staff.picture.image.pixel(319, 719), Some(RED));
        assert_eq!(
            staff.picture.image.pixel(320, 300),
            Some([0, 0, 0, 0]),
            "clear about the box"
        );
        assert_eq!(staff.picture.image.pixel(100, 239), Some([0, 0, 0, 0]));
        assert_eq!(
            SheetImage::from_png(&staff.picture.png).expect("the bytes are a PNG").w,
            1000,
            "the bytes as they came"
        );
        // The head: the top right quarter.
        let head = &came[2];
        assert_eq!(head.told, Some(Rect::from_corners(640, 0, 1280, 480)));
        assert_eq!(head.picture.image.pixel(700, 200), Some(GREEN));
        assert_eq!(head.picture.image.pixel(600, 200), Some([0, 0, 0, 0]));
        // Each layer said as it came, in the order they came.
        let said: Vec<u32> = events
            .iter()
            .filter_map(|event| match event {
                Event::Piece { piece, .. } => Some(piece.z),
                _ => None,
            })
            .collect();
        assert_eq!(said, [2, 0, 1]);
        assert_eq!(stages(&events), [Stage::Working, Stage::Downloading]);
        assert_eq!(scripted.asked().len(), 4);
    }

    #[test]
    fn a_layer_of_another_size_and_no_box_is_the_whole_picture_taken_to_the_size_sent() {
        let (ark, sent, scripted) = standing("seedream-5.5", Task::Decompose);
        scripted.with("/layers/", vec![Reply::flat(640, 480, GREEN)]).with(
            ASKED,
            vec![Reply::ok(json!({"data": [
                {"url": "http://127.0.0.1/layers/base.png", "size": "640x480", "z_index": 0}
            ]}))],
        );
        let outcome = ark
            .send(&sent, &mut |_| {}, Cancel::default())
            .expect("the run itself went");
        let came = layers(&outcome);
        assert_eq!(
            (came.len(), came[0].picture.image.w, came[0].picture.image.h),
            (1, 1280, 960)
        );
        assert_eq!(came[0].picture.image.pixel(1279, 959), Some(GREEN));
    }

    #[test]
    fn the_refusals_of_the_ark_are_read_by_its_codes() {
        let (ark, sent, scripted) = standing("seedream-5.5", Task::Generate);
        scripted.with(
            ASKED,
            vec![
                Reply::refused(
                    404,
                    "ModelNotOpen",
                    "The model `doubao-seedream-5-5-261028` has not been activated",
                ),
                Reply::refused(
                    404,
                    "InvalidEndpointOrModel.NotFound",
                    "The model `doubao-seedream-5-9-999999` does not exist",
                ),
                Reply::refused(429, "RateLimitExceeded", "The request is rate limited"),
                Reply::refused(504, "ResponseTimeout", "The request timed out"),
                Reply::refused(500, "InternalServiceError", "An internal error occurred"),
                Reply::refused(
                    400,
                    "OutputImageSensitiveContentDetected",
                    "The output image was detected as sensitive",
                ),
                Reply::refused(401, "AuthenticationError", "The API key is invalid"),
                Reply::refused(402, "AccountOverdueError", "The account is overdue"),
                Reply::ok(json!({"data": []})),
                Reply::ok(json!({"data": [{"size": "1280x960"}]})),
                Reply::Json(200, json!({"data": "none"})),
            ],
        );
        let run = || {
            ark.send(&sent, &mut |_| {}, Cancel::default())
                .expect("the run itself went")
        };
        let not_open = failed(&run());
        let kinds: Vec<Kind> = (0..10).map(|_| failed(&run()).kind).collect();
        assert_eq!(
            kinds,
            [
                Kind::Invalid,
                Kind::RateLimited,
                Kind::TimedOut,
                Kind::Server,
                Kind::Refused,
                Kind::Auth,
                Kind::Quota,
                Kind::Server,
                Kind::Server,
                Kind::Server,
            ]
        );
        assert_eq!(not_open.kind, Kind::NotActivated);
        assert_eq!(
            not_open.message,
            "the service answered 404: The model `doubao-seedream-5-5-261028` has not been activated"
        );
        assert!(not_open.raw.contains("ModelNotOpen"));
        assert_eq!(scripted.asked_at(ASKED).len(), 11);
        let _ = Outcome::Stopped;
    }

    #[test]
    fn stopped_while_waiting_is_stopped_at_once() {
        let (ark, sent, scripted) = standing("seedream-5.5", Task::Generate);
        scripted.with(
            ASKED,
            vec![Reply::Hold(
                Duration::from_millis(400),
                Box::new(Reply::ok(json!({"data": []}))),
            )],
        );
        let cancel = Cancel::default();
        stop_later(cancel.clone(), Duration::from_millis(100));
        let started = std::time::Instant::now();
        let outcome = ark.send(&sent, &mut |_| {}, cancel).expect("the run itself went");
        assert!(matches!(outcome, Outcome::Stopped), "{outcome:?}");
        assert!(
            started.elapsed() < Duration::from_millis(350),
            "{:?}",
            started.elapsed()
        );
    }

    #[test]
    fn a_picture_that_is_no_picture_is_the_service_s_fault() {
        let (ark, sent, scripted) = standing("seedream-5.5", Task::Generate);
        scripted
            .with("/tos/", vec![Reply::Bytes(200, "image/png", b"not a picture".to_vec())])
            .with(
                ASKED,
                vec![Reply::ok(json!({"data": [{"url": "http://127.0.0.1/tos/x.png"}]}))],
            );
        let failure = failed(
            &ark.send(&sent, &mut |_| {}, Cancel::default())
                .expect("the run itself went"),
        );
        assert_eq!(failure.kind, Kind::Server);
        assert!(failure.message.contains("cannot be read"), "{failure:?}");
    }
}
