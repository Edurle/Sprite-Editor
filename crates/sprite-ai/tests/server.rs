//! The layer that really sends, against a server of this machine answering from a script.
//!
//! Nothing here leaves the machine: the server listens on 127.0.0.1 at a port of its own, and the keys are made
//! up. What is held is what goes over the wire and what comes back of it: an answer as it was given, a refusal as
//! an answer and not a failure, nothing in time, no one there, and a picture that is not at its address.

use std::{
    net::{Ipv4Addr, TcpListener},
    time::{Duration, Instant},
};

use serde_json::json;
use sprite_ai::{
    Job, Stage, Task,
    fake::{Reply, Script, server::Server},
    http::{Online, Unreached, Wire},
};

/// A picture `w x h` of one colour.
fn flat(w: i32, h: i32, bgra: [u8; 4]) -> sprite_core::SheetImage {
    let mut image = sprite_core::SheetImage::new(w, h);
    for pixel in image.bgra.chunks_exact_mut(4) {
        pixel.copy_from_slice(&bgra);
    }
    image
}

#[test]
fn what_goes_over_the_wire_is_what_was_asked_and_what_the_script_answers_comes_back() {
    let server = Server::start(Script::new());
    let picture = flat(12, 8, [1, 2, 3, 255]);
    server
        .script()
        .with("/picture/", vec![Reply::png(&picture)])
        .with("/asked", vec![Reply::ok(json!({ "said": "yes" }))]);
    let url = format!("{}/asked", server.url);
    let answer = Online
        .post(&url, "sk-made-up", br#"{"ask": 1}"#, Duration::from_secs(5))
        .expect("an answer");
    assert_eq!(
        (answer.status, answer.body.as_slice()),
        (200, br#"{"said":"yes"}"#.as_slice())
    );
    assert!(
        answer
            .request_id
            .as_deref()
            .is_some_and(|mark| mark.starts_with("fake-")),
        "the service's mark, from its headers: {:?}",
        answer.request_id
    );
    // What was asked: the method, the path, the key in the header and the body as it was.
    let asked = server.asked();
    assert_eq!(asked.len(), 1);
    assert_eq!((asked[0].method.as_str(), asked[0].path.as_str()), ("POST", "/asked"));
    assert_eq!(asked[0].header("authorization"), Some("Bearer sk-made-up"));
    assert_eq!(asked[0].header("content-type"), Some("application/json"));
    assert_eq!(asked[0].body, br#"{"ask": 1}"#);
    // A picture from its address, and no key with it.
    let fetched = Online
        .get(&format!("{}/picture/one.png", server.url), Duration::from_secs(5))
        .expect("the picture");
    assert_eq!(fetched, picture.png().expect("a PNG"));
    let fetched = server.asked()[1].clone();
    assert_eq!(
        (fetched.method.as_str(), fetched.path.as_str()),
        ("GET", "/picture/one.png")
    );
    assert!(fetched.header("authorization").is_none(), "{:?}", fetched.headers);
    // An address that answers anything but well was not the picture's.
    server
        .script()
        .with("/gone/", vec![Reply::Bytes(403, "text/plain", b"expired".to_vec())]);
    let gone = Online.get(&format!("{}/gone/one.png", server.url), Duration::from_secs(5));
    assert_eq!(
        gone.expect_err("not there"),
        Unreached::network("the picture was not there: 403")
    );
}

#[test]
fn a_refusal_is_an_answer_and_nothing_in_time_or_no_one_there_is_nothing() {
    let server = Server::start(Script::new());
    server.script().with(
        "/refused",
        vec![Reply::refused(401, "InvalidApiKey", "Invalid API-key provided.")],
    );
    let refused = Online
        .post(&format!("{}/refused", server.url), "k", b"{}", Duration::from_secs(5))
        .expect("a refusal is an answer");
    assert_eq!(refused.status, 401);
    assert!(String::from_utf8_lossy(&refused.body).contains("InvalidApiKey"));
    // Held longer than the one asking waits: nothing in time, and said so.
    server.script().with(
        "/slow",
        vec![Reply::Hold(Duration::from_millis(400), Box::new(Reply::ok(json!({}))))],
    );
    let started = Instant::now();
    let late = Online
        .post(&format!("{}/slow", server.url), "k", b"{}", Duration::from_millis(100))
        .expect_err("nothing in time");
    assert!(late.timed_out, "{late:?}");
    assert!(
        started.elapsed() < Duration::from_millis(300),
        "{:?}",
        started.elapsed()
    );
    // A port nobody listens at: no one there.
    let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .expect("a port")
        .local_addr()
        .expect("where")
        .port();
    let nowhere = Online
        .post(
            &format!("http://127.0.0.1:{port}/x"),
            "k",
            b"{}",
            Duration::from_secs(5),
        )
        .expect_err("no one there");
    assert!(!nowhere.timed_out, "{nowhere:?}");
}

#[test]
fn a_run_against_the_server_comes_back_through_the_real_layer() {
    let server = Server::start(Script::new());
    let catalog = server.catalog();
    let picture = flat(1280, 960, [9, 8, 7, 255]);
    let encoded = Reply::png(&picture);
    let Reply::Bytes(_, _, png) = &encoded else {
        unreachable!("a picture is bytes")
    };
    use base64::Engine as _;
    server.script().with(
        "/images/generations",
        vec![Reply::ok(json!({
            "data": [{ "b64_json": base64::engine::general_purpose::STANDARD.encode(png), "revised_prompt": "a slime" }]
        }))],
    );
    let mut job = Job::new("minimax-h3", Task::Generate, "a blue slime");
    job.size = Some((1280, 960));
    let mut stages: Vec<Stage> = Vec::new();
    let outcome = sprite_ai::run(
        &job,
        &catalog,
        &std::env::temp_dir(),
        &mut |event| {
            if let sprite_ai::Event::Stage(stage) = event {
                stages.push(stage);
            }
        },
        Default::default(),
    )
    .expect("the run itself went");
    let sprite_ai::Outcome::Done { pictures, notes, .. } = outcome else {
        panic!("nothing came: {outcome:?}")
    };
    assert_eq!(
        (pictures.len(), pictures[0].image.w, pictures[0].image.h),
        (1, 1280, 960)
    );
    assert_eq!(pictures[0].image.pixel(0, 0), Some([9, 8, 7, 255]));
    assert_eq!(notes, ["the service rewrote the prompt: a slime"]);
    assert_eq!(stages, [Stage::Loading, Stage::Working]);
    assert_eq!(
        server.asked()[0].header("authorization"),
        Some("Bearer sk-said-in-the-view")
    );
    // The key is not among what the server was handed on paper's accounts: it is in the header, and only there.
    assert!(
        server.bodies_at("/images/generations")[0]
            .to_string()
            .find("sk-said-in-the-view")
            .is_none()
    );
}
