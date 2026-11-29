//! Image generation and editing through `sd-cli`, stable-diffusion.cpp's program, run as a child process.
//!
//! A [`Request`] over the [`Models`] it runs on becomes sd-cli's arguments; what sd-cli writes becomes [`Event`]s
//! while it runs; and a run ends in an [`Outcome`]. Nothing here needs a window, and `run` does not return until
//! sd-cli is gone, so a run goes on a background thread. The binary `sd-cli-fake` stands in for sd-cli in tests.

pub mod events;
pub mod request;
pub mod run;

pub use events::{Event, Stage};
pub use request::{Encoder, Kind, Models, Request, Seed, argv, check};
pub use run::{Cancel, Outcome, PINNED, Picture, Version, ran_out, run, run_with, version};
