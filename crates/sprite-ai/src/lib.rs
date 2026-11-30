//! The model layer: image models, on this machine and online, asked the same way.
//!
//! Whoever asks says a [`job::Job`]: which model, what is to be done, the words, the pictures and the region. Which
//! models there are and what each can do is the catalogue's, read from a JSON file ([`catalog`]). What each model
//! is then told is the backends' business: `sd-cli` through `sprite-gen` on this machine, and three services
//! online over a thin [`http`] layer. What comes back is said one way for them all ([`events`]), by [`runner::run`],
//! which also does what is done the same for every model: settles the size, passes the region, and asks again in
//! tiles when the card runs out.

pub mod backend;
pub mod catalog;
pub mod events;
#[cfg(feature = "fake")]
pub mod fake;
pub mod http;
pub mod job;
pub mod runner;
#[cfg(test)]
pub(crate) mod testkit;

pub use catalog::{Catalog, File, Local, Missing, Model, Provider, built_in};
pub use events::{Event, Failure, Kind, LayerPiece, Outcome, Stage};
pub use job::{Input, Job, Task, Way};
pub use runner::run;
pub use sprite_gen::{Cancel, Picture};
