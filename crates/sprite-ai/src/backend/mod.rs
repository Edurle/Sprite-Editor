//! Who answers for a model, and how each of them is told.
//!
//! [`Sent`] is a job made ready for a model: its pictures at the size the model takes, its region as the model
//! takes one, its words with what is added to them. A [`Backend`] takes a `Sent` and answers with an
//! [`Outcome`], saying what goes on by [`Event`]s on the way. [`sdcli`] runs a model on this machine;
//! [`qwen`], [`ark`] and [`minimax`] ask a service, over what they share in [`online`].

pub mod ark;
pub mod minimax;
pub(crate) mod online;
pub mod qwen;
pub mod sdcli;

use std::{path::PathBuf, sync::Arc};

use anyhow::{Context as _, Result, bail};

use crate::{
    Cancel, Event, Outcome,
    catalog::{Catalog, Model, PROTOCOLS, Provider},
    http::Wire,
    job::{Input, Params, Task},
};

/// A job made ready for a model.
#[derive(Clone, Debug)]
pub struct Sent {
    pub model: Model,
    /// The service that answers for it, when one does.
    pub provider: Option<Provider>,
    pub task: Task,
    pub prompt: String,
    pub negative: Option<String>,
    /// The pictures the model is shown, at the size it takes: the one that is changed among them, painted into
    /// when the region is painted.
    pub images: Vec<Input>,
    /// The region, at the size the model takes, when the model takes one of its own.
    pub region: Option<sprite_core::Mask>,
    /// The size the pictures are sent at, and what comes should be.
    pub size: (i32, i32),
    pub count: u32,
    pub seed: Option<i64>,
    /// Whether a clear background is asked for, as far as the model can be asked.
    pub transparent: bool,
    /// The model's parameters, and those of the job.
    pub params: Params,
    /// Where a run that fails keeps what it wrote.
    pub root: PathBuf,
}

/// One who answers for a model.
pub trait Backend: Send + Sync {
    /// Who answers: `sd-cli`, or the service's protocol.
    fn name(&self) -> &'static str;

    /// Asks for what `sent` says, saying what goes on, until it is answered, refused, or stopped.
    fn send(&self, sent: &Sent, sink: &mut dyn FnMut(Event), cancel: Cancel) -> Result<Outcome>;
}

/// The one who answers for `model`: `sd-cli` with the settings' files, or the service by its protocol.
pub fn answering(catalog: &Catalog, model: &Model, wire: Arc<dyn Wire>) -> Result<Box<dyn Backend>> {
    if model.is_local() {
        let local = catalog.local(&model.id).with_context(|| {
            format!(
                "{} is of sd-cli and the settings have no model of that name",
                model.name
            )
        })?;
        let cli = local.cli.clone().with_context(|| {
            format!(
                "{} runs through sd-cli, and where sd-cli is has not been said",
                model.name
            )
        })?;
        return Ok(Box::new(sdcli::Sdcli::new(cli, local.models.clone())));
    }
    let named = model.provider.as_deref().unwrap_or_default();
    let provider = catalog
        .provider(model)
        .with_context(|| format!("{} is asked of the provider {named:?}, which is not here", model.name))?;
    let key = catalog
        .key(named)
        .with_context(|| format!("there is no key to ask {named:?} for {}", model.name))?
        .to_owned();
    match provider.protocol.as_str() {
        "qwen" => Ok(Box::new(qwen::Qwen::new(provider.clone(), key, wire)?)),
        "ark" => Ok(Box::new(ark::Ark::new(provider.clone(), key, wire)?)),
        "minimax" => Ok(Box::new(minimax::Minimax::new(provider.clone(), key, wire)?)),
        other => bail!(
            "the provider speaks {other:?}, and the protocols here are {}",
            PROTOCOLS.join(", ")
        ),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crate::fake::Scripted;
    use crate::http::Wire;
    use crate::testkit::{self, KEYS, local, provider};

    use super::answering;

    #[test]
    fn a_model_is_answered_by_its_provider_s_protocol_or_by_sd_cli_with_its_files() {
        let wire: Arc<dyn Wire> = Arc::new(Scripted::default());
        // Online, with a key: by the protocol the provider speaks.
        let catalog = testkit::catalog(Vec::new(), &KEYS);
        for (id, protocol) in [
            ("qwen-2.1-turbo", "qwen"),
            ("seedream-5.5", "ark"),
            ("minimax-h3", "minimax"),
        ] {
            let backend =
                answering(&catalog, catalog.model(id).expect("the model"), Arc::clone(&wire)).expect("a backend");
            assert_eq!(backend.name(), protocol, "{id}");
        }
        // Without a key nothing answers, and it is said before anything is sent.
        let keyless = testkit::catalog(Vec::new(), &[]);
        let error = answering(
            &keyless,
            keyless.model("qwen-2.1-turbo").expect("the model"),
            Arc::clone(&wire),
        )
        .err()
        .expect("no key: nothing answers");
        assert!(error.to_string().contains("no key to ask \"bailian\""), "{error:#}");
        // Of this machine: by sd-cli, with the settings' files.
        let catalog = testkit::catalog(vec![local("Qwen", Some("/bin/sd-cli"))], &[]);
        let backend =
            answering(&catalog, catalog.model("Qwen").expect("the model"), Arc::clone(&wire)).expect("a backend");
        assert_eq!(backend.name(), "sd-cli");
        // With no sd-cli said, said so.
        let catalog = testkit::catalog(vec![local("Qwen", None)], &[]);
        let error = answering(&catalog, catalog.model("Qwen").expect("the model"), Arc::clone(&wire))
            .err()
            .expect("no cli: nothing answers");
        assert!(
            error.to_string().contains("where sd-cli is has not been said"),
            "{error:#}"
        );
        // A model asked of a provider that is not here.
        let stray = crate::Model {
            provider: Some("nowhere".to_owned()),
            ..crate::Model::default()
        };
        assert!(answering(&catalog, &stray, Arc::clone(&wire)).is_err());
    }

    #[test]
    fn nothing_answers_over_plain_http_to_anywhere_but_this_machine() {
        let wire: Arc<dyn Wire> = Arc::new(Scripted::default());
        let mut file = crate::built_in().clone();
        let mut far = provider("ark");
        far.base_url = "http://ark.example.com/api/v3".to_owned();
        file.providers.insert("volcengine".to_owned(), far);
        let keys = KEYS
            .iter()
            .map(|(id, key)| ((*id).to_owned(), (*key).to_owned()))
            .collect();
        let catalog = crate::Catalog::new(&file, None, Vec::new(), keys).0;
        let error = answering(&catalog, catalog.model("seedream-5.5").expect("the model"), wire)
            .err()
            .expect("not over plain HTTP: nothing answers");
        assert!(error.to_string().contains("not sent over plain HTTP"), "{error:#}");
    }
}
