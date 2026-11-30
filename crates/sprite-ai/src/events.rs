//! What comes back from a model while it works and when it is done, whoever the model is.

use std::{path::PathBuf, time::Duration};

use sprite_core::{SheetImage, rect::Rect};

pub use sprite_gen::Picture;

/// What the model is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Stage {
    /// Loading its files, or waiting for the service to take the request.
    Loading,
    /// Sampling, or the service making the picture.
    Working,
    /// Decoding what was sampled.
    Decoding,
    /// Fetching the picture from the address the service gave.
    Downloading,
}

/// One thing learned of a run while it goes on.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Stage(Stage),
    /// A sampling step: `done` of `total`, with the time left when the model says it. Local models alone.
    Step {
        done: u32,
        total: u32,
        eta: Option<Duration>,
    },
    /// The picture as it stands while it is sampled. Local models alone.
    Preview(std::sync::Arc<SheetImage>),
    /// Picture `at` of those asked for, made.
    Picture {
        at: usize,
        picture: std::sync::Arc<Picture>,
    },
    /// Layer `at` of a picture split into layers, fetched.
    Piece {
        at: usize,
        piece: LayerPiece,
    },
    /// The family `sd-cli` made its model out to be, with its file.
    Family(String),
    /// Something said of the run that is no failure: that the service rewrote the prompt, or what it left out.
    Note(String),
    /// The graphics card ran out, and the model layer asks again with the decoding in tiles.
    Again,
}

/// One layer of a picture a service split into layers: the layer as large as the picture, clear about it.
#[derive(Clone, Debug, PartialEq)]
pub struct LayerPiece {
    /// The layer on the whole canvas of the picture it was cut out of.
    pub picture: Picture,
    /// The order the service stacks the layers in: 0 is the picture with every part taken out of it.
    pub z: u32,
    pub name: Option<String>,
    pub description: Option<String>,
    /// The box the service said the layer lies in, on the picture.
    pub told: Option<Rect>,
}

/// How a run ended.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// The model gave what was asked for.
    Done {
        pictures: Vec<Picture>,
        /// The layers of a picture split into layers, by the order the service stacks them in; none otherwise.
        layers: Vec<LayerPiece>,
        notes: Vec<String>,
        /// It was asked a second time, the card having run out, and came so.
        again: bool,
        seconds: f64,
    },
    /// The run was stopped as asked.
    Stopped,
    /// Nothing came.
    Failed(Failure),
}

/// Why nothing came.
#[derive(Clone, Debug, PartialEq)]
pub struct Failure {
    pub kind: Kind,
    /// What went wrong, as a line: what `sd-cli` said of it, or what was found wrong here.
    pub message: String,
    /// What the other side said, as it said it.
    pub raw: String,
    /// The service's mark of the request, for its support.
    pub request_id: Option<String>,
    /// The folder a run of `sd-cli` that failed was kept in, for looking into.
    pub dir: Option<PathBuf>,
    /// The run was already asked again with the decoding in tiles.
    pub again: bool,
}

impl Failure {
    /// A failure the model layer found itself, before or after asking anything: nothing was said by anyone.
    pub fn here(kind: Kind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            raw: String::new(),
            request_id: None,
            dir: None,
            again: false,
        }
    }
}

/// The kinds of nothing coming, whoever is to blame.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// What was asked for does not hold together, or the service would not take it: a size, a region, a name.
    Invalid,
    /// The tool or the key is not there: no `sd-cli`, no key.
    Unavailable,
    /// The key is not taken.
    Auth,
    /// The model is not switched on for the account yet.
    NotActivated,
    /// The account has no credit left.
    Quota,
    /// The service's review would not have it: the picture or the words.
    Refused,
    /// Too much was asked at once.
    RateLimited,
    /// Nothing came in time.
    TimedOut,
    /// The service could not be reached.
    Network,
    /// The service failed, or `sd-cli` did.
    Server,
    /// The graphics card ran out of memory.
    OutOfMemory,
}

#[cfg(test)]
mod tests {
    use super::{Failure, Kind};

    #[test]
    fn a_failure_found_here_says_who_is_to_blame_and_nothing_else() {
        let failure = Failure::here(Kind::Invalid, "the mask is 2 x 2 and the picture 4 x 4");
        assert_eq!(failure.kind, Kind::Invalid);
        assert_eq!(failure.message, "the mask is 2 x 2 and the picture 4 x 4");
        assert!(failure.raw.is_empty() && failure.request_id.is_none() && failure.dir.is_none() && !failure.again);
    }
}
