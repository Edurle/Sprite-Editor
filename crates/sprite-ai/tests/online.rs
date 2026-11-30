//! The services as they are, asked for real.
//!
//! Each of these costs a little money, so they run only when `SPRITE_AI_ONLINE=1` is in the environment and the
//! service asked has its key there (`BAILIAN_API_KEY`, `ARK_API_KEY`, `MINIMAX_API_KEY`); without either they say
//! that they ran nothing and pass. The pictures are made up here, a green field with an orange bar and two other
//! things on it, and nothing of anyone's own is sent.
//!
//!   SPRITE_AI_ONLINE=1 cargo test --release -p sprite-ai --test online -- --nocapture --test-threads=1

use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::atomic::{AtomicU32, Ordering},
    time::Instant,
};

use sprite_ai::{Cancel, Catalog, Event, Input, Job, Kind, Outcome, Stage, Task, built_in};
use sprite_core::{SheetImage, rect::Rect};

/// Where the bar stands on the field, in pixels.
const BAR: Rect = Rect::new(520, 200, 80, 1100);
/// The field's green, blue, green, red, alpha.
const GREEN: [u8; 4] = [0, 255, 0, 255];
/// The bar's orange.
const ORANGE: [u8; 4] = [0, 96, 255, 255];
/// A blue circle's blue.
const BLUE: [u8; 4] = [255, 0, 0, 255];
/// A red square's red.
const RED: [u8; 4] = [0, 0, 255, 255];

/// Whether the real services are to be asked.
fn asked() -> bool {
    std::env::var("SPRITE_AI_ONLINE").is_ok_and(|said| said.trim() == "1")
}

/// The catalogue over the built-in models, with the keys the environment holds.
fn catalogue(keys: BTreeMap<String, String>) -> Catalog {
    Catalog::new(built_in(), None, Vec::new(), keys).0
}

/// Whether the service answering for `id` has its key in the environment.
fn keyed(catalog: &Catalog, id: &str) -> bool {
    catalog
        .model(id)
        .and_then(|model| model.provider.as_deref())
        .and_then(|provider| catalog.key(provider))
        .is_some()
}

/// Paints `rect` of `image` with `colour`.
fn paint(image: &mut SheetImage, rect: Rect, colour: [u8; 4]) {
    for y in rect.y..rect.bottom() {
        for x in rect.x..rect.right() {
            let at = ((y * image.w + x) * 4) as usize;
            image.bgra[at..at + 4].copy_from_slice(&colour);
        }
    }
}

/// The field with the bar on it, 768 x 1376: the picture the bar is cut out of.
fn field() -> SheetImage {
    let mut image = SheetImage::new(768, 1376);
    for pixel in image.bgra.chunks_exact_mut(4) {
        pixel.copy_from_slice(&GREEN);
    }
    paint(&mut image, BAR, ORANGE);
    image
}

/// The field with three things on it: the bar, a blue disc above left, and a red square below left.
fn three_things() -> SheetImage {
    let mut image = field();
    // A disc of radius 80 about (160, 300), painted pixel by pixel.
    for y in 220..380 {
        for x in 80..240 {
            if (x - 160) * (x - 160) + (y - 300) * (y - 300) <= 80 * 80 {
                paint(&mut image, Rect::new(x, y, 1, 1), BLUE);
            }
        }
    }
    paint(&mut image, Rect::new(80, 800, 160, 160), RED);
    image
}

/// A folder of the run's own.
fn root() -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let root = std::env::temp_dir().join(format!(
        "sprite-ai-online-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("the folder for the run");
    root
}

/// Asks for `job`, saying how long it took and what it went through.
fn run(job: &Job, catalog: &Catalog) -> Outcome {
    let started = Instant::now();
    let mut stages: Vec<Stage> = Vec::new();
    let root = root();
    let outcome = sprite_ai::run(job, catalog, &root, &mut |event| {
        if let Event::Stage(stage) = event {
            stages.push(stage);
        }
    }, Cancel::default())
    .expect("the run itself went");
    // Nothing here looks into the folder afterwards, so it is taken away: what a failure kept in it too, for the
    // failure is said whole here.
    let _ = std::fs::remove_dir_all(&root);
    eprintln!(
        "online: {} {} took {:.1} s, through {:?}",
        job.model,
        job.task.name(),
        started.elapsed().as_secs_f64(),
        stages
    );
    outcome
}

/// The job of cutting the bar out of the field with `model`, a clear background asked for.
fn cutting(model: &str) -> Job {
    let mut job = Job::new(
        model,
        Task::Edit,
        "Keep only the orange bar: the plain orange vertical bar on the right. Keep it exactly as it is, in the \
         same position and size. Remove the green background and everything else.",
    );
    job.images.push(Input::Base(field()));
    job.seed = Some(7);
    job.transparent = true;
    job
}

/// The pictures that came; what did not come is said whole.
fn came(outcome: Outcome) -> sprite_ai::Picture {
    match outcome {
        Outcome::Done { mut pictures, .. } => {
            assert_eq!(pictures.len(), 1, "one picture was asked for");
            pictures.remove(0)
        }
        Outcome::Stopped => panic!("stopped, and nothing asked it"),
        Outcome::Failed(failure) => panic!("{failure:?}"),
    }
}

/// Whether every pixel that shows of `image` lies in `rect`, to `slack` pixels out.
fn shows_only_in(image: &SheetImage, rect: Rect, slack: i32) -> bool {
    let allowed = Rect::new(rect.x - slack, rect.y - slack, rect.w + 2 * slack, rect.h + 2 * slack);
    image
        .bgra
        .chunks_exact(4)
        .enumerate()
        .filter(|(_, pixel)| pixel[3] >= 128)
        .all(|(at, _)| allowed.contains((at % image.w as usize) as i32, (at / image.w as usize) as i32))
}

#[test]
fn bailian_cuts_the_bar_out_where_it_stood() {
    if !asked() {
        eprintln!("online: SPRITE_AI_ONLINE is not 1: ran nothing");
        return;
    }
    let catalog = catalogue(BTreeMap::new());
    if !keyed(&catalog, "qwen-2.1-turbo") {
        eprintln!("online: no BAILIAN_API_KEY in the environment: ran nothing");
        return;
    }
    let picture = came(run(&cutting("qwen-2.1-turbo"), &catalog));
    // The size asked for, to the pixel; what shows all in the bar's box, a few pixels out for its edge.
    assert_eq!((picture.image.w, picture.image.h), (768, 1376));
    assert!(shows_only_in(&picture.image, BAR, 24), "what shows is not all in the bar's box");
    // And something shows: about the bar's own area, a third either way.
    let shown = picture.image.bgra.chunks_exact(4).filter(|pixel| pixel[3] >= 128).count();
    let area = (BAR.w * BAR.h) as usize;
    assert!(shown * 2 > area && shown < area * 2, "{shown} pixels show, the bar is {area}");
}

#[test]
fn ark_cuts_the_bar_out_where_it_stood_with_a_clean_edge() {
    if !asked() {
        eprintln!("online: SPRITE_AI_ONLINE is not 1: ran nothing");
        return;
    }
    let catalog = catalogue(BTreeMap::new());
    if !keyed(&catalog, "seedream-5.5") {
        eprintln!("online: no ARK_API_KEY in the environment: ran nothing");
        return;
    }
    // Seedream takes no seed, and one asked for is refused before anything is sent: none is.
    let mut job = cutting("seedream-5.5");
    job.seed = None;
    let picture = came(run(&job, &catalog));
    assert_eq!((picture.image.w, picture.image.h), (768, 1376));
    assert!(shows_only_in(&picture.image, BAR, 24), "what shows is not all in the bar's box");
    let shown = picture.image.bgra.chunks_exact(4).filter(|pixel| pixel[3] >= 128).count();
    let area = (BAR.w * BAR.h) as usize;
    assert!(shown * 2 > area && shown < area * 2, "{shown} pixels show, the bar is {area}");
    // The field shows nothing at all, corner and middle alike: the clear is clean.
    for (x, y) in [(0, 0), (383, 688), (767, 1375), (100, 1000)] {
        assert_eq!(picture.image.pixel(x, y).map(|pixel| pixel[3]), Some(0), "({x}, {y}) still shows");
    }
}

#[test]
fn ark_splits_a_picture_of_three_things_into_layers() {
    if !asked() {
        eprintln!("online: SPRITE_AI_ONLINE is not 1: ran nothing");
        return;
    }
    let catalog = catalogue(BTreeMap::new());
    if !keyed(&catalog, "seedream-5.5") {
        eprintln!("online: no ARK_API_KEY in the environment: ran nothing");
        return;
    }
    let mut job = Job::new(
        "seedream-5.5",
        Task::Decompose,
        "把画面里的三个东西各自拆成一层：右边的橙色长条、左上的蓝色圆、左下的红色方块。拆走它们的地方补成绿底。",
    );
    job.images.push(Input::Base(three_things()));
    job.count = 8;
    let outcome = run(&job, &catalog);
    let Outcome::Done { layers, .. } = outcome else {
        panic!("{outcome:?}")
    };
    // A base, and a layer to each thing, with names; every one the size of the picture.
    assert!(layers.len() >= 4, "{} layers came: {:?}", layers.len(), layers.len());
    assert_eq!(layers[0].z, 0, "the base is at the bottom");
    for layer in &layers {
        assert_eq!((layer.picture.image.w, layer.picture.image.h), (768, 1376));
    }
    let named = layers.iter().skip(1).filter(|layer| layer.name.is_some()).count();
    assert_eq!(named, layers.len() - 1, "every layer but the base says what it is");
    eprintln!(
        "online: the layers: {}",
        layers.iter().map(|layer| layer.name.clone().unwrap_or_else(|| "(base)".to_owned())).collect::<Vec<_>>().join(" | ")
    );
}

#[test]
fn a_wrong_key_is_said_to_be_the_key_s_fault() {
    if !asked() {
        eprintln!("online: SPRITE_AI_ONLINE is not 1: ran nothing");
        return;
    }
    let plain = catalogue(BTreeMap::new());
    // A key that is no key, said for every service whose real key is in the environment: nothing is made, and
    // nothing is paid for.
    let wrong: BTreeMap<String, String> = ["bailian", "volcengine", "minimax"]
        .into_iter()
        .filter(|provider| plain.key(provider).is_some())
        .map(|provider| (provider.to_owned(), "sk-not-the-key".to_owned()))
        .collect();
    if wrong.is_empty() {
        eprintln!("online: no key in the environment for any service: ran nothing");
        return;
    }
    let catalog = catalogue(wrong);
    for id in ["qwen-2.1-turbo", "seedream-5.5", "minimax-h3"] {
        if !keyed(&catalog, id) {
            continue;
        }
        let mut job = Job::new(id, Task::Generate, "a blue slime");
        job.size = Some((1280, 960));
        let outcome = run(&job, &catalog);
        let Outcome::Failed(failure) = outcome else {
            panic!("{id} took a key that is no key: {outcome:?}")
        };
        assert_eq!(failure.kind, Kind::Auth, "{id}: {failure:?}");
        assert!(!failure.raw.contains("sk-not-the-key"), "{id}: the key is kept out of what is said: {failure:?}");
    }
}
