//! Permission handlers the mods provide: their ids as gathered, the selection from
//! `permission-handler`, and the handler that asks the providing mod through
//! `permission_handler_query`. A failed answer is an explicit error, never a grant. Side: server.
//!
//! The permission service (`permission_service.rs`) provides `PermissionHandler`,
//! `register_handler_factory`, `finish_gathering` and `query`.

use super::permission_service::{
    DEFAULT_HANDLER_ID, ModAnswers, PermissionHandler, PermissionService,
};
use mod_api::{
    NodeDefault, PermissionContext, PermissionError, PermissionNode, PermissionValue,
    PermissionValueType,
};

/// A handler a mod provided. Every query goes to that mod alone: the other mods are not called
/// (`permission_handler_query` is asked of its provider only). Side: server.
pub(crate) struct ModPermissionHandler {
    id: String,
    owner: String,
}

impl ModPermissionHandler {
    /// The handler `id` that the mod `owner` provides.
    pub(crate) fn new(id: &str, owner: &str) -> Self {
        Self {
            id: id.to_owned(),
            owner: owner.to_owned(),
        }
    }
}

impl PermissionHandler for ModPermissionHandler {
    fn id(&self) -> &str {
        &self.id
    }

    /// Refuses without a grant: no answer, an answer from another mod, a value of the wrong type
    /// and a failed answer are all errors. Side: server.
    fn query(
        &mut self,
        node: &PermissionNode,
        default: &NodeDefault,
        online: Option<u128>,
        uuid: u128,
        contexts: &[PermissionContext],
        answers: &mut dyn ModAnswers,
    ) -> Result<PermissionValue, PermissionError> {
        let Some(answered) =
            answers.answer(&self.id, &self.owner, node, default, online, uuid, contexts)
        else {
            log::warn!(
                "permission node \"{}\": handler \"{}\" got no answer from mod \"{}\"",
                node.name,
                self.id,
                self.owner
            );
            return Err(PermissionError::HandlerFailed);
        };
        if answered.mod_id != self.owner {
            log::warn!(
                "permission node \"{}\": handler \"{}\" was answered by mod \"{}\", not by its provider \"{}\"",
                node.name,
                self.id,
                answered.mod_id,
                self.owner
            );
            return Err(PermissionError::HandlerFailed);
        }
        match answered.answer {
            Ok(value) if value_matches(&value, &node.value_type) => Ok(value),
            Ok(_) => {
                log::warn!(
                    "permission node \"{}\": handler \"{}\" answered a value of another type",
                    node.name,
                    self.id
                );
                Err(PermissionError::WrongType)
            }
            Err(error) => {
                log::warn!(
                    "permission node \"{}\": handler \"{}\" failed in mod \"{}\"",
                    node.name,
                    self.id,
                    self.owner
                );
                Err(error)
            }
        }
    }
}

/// Whether `value` has the declared type `ty`. Side: server.
fn value_matches(value: &PermissionValue, ty: &PermissionValueType) -> bool {
    matches!(
        (value, ty),
        (PermissionValue::Boolean(_), PermissionValueType::Boolean)
            | (PermissionValue::Integer(_), PermissionValueType::Integer)
            | (PermissionValue::String(_), PermissionValueType::String)
            | (PermissionValue::Text(_), PermissionValueType::Text)
    )
}

/// What `permission-handler` asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ConfiguredHandler {
    /// An empty setting, or `default`: the built-in handler answers.
    BuiltIn,
    /// A handler some mod gathered.
    Gathered(String),
    /// A handler id no mod gathered (a typo, or the handler mod missing, disabled or failed to
    /// load): a custom handler was configured and none could be selected, so no query is answered.
    Missing(String),
}

/// The handler `permission-handler` asks for. Side: server.
pub(crate) fn configured_handler(configured: &str, gathered: &[(&str, &str)]) -> ConfiguredHandler {
    if configured.is_empty() || configured == DEFAULT_HANDLER_ID {
        return ConfiguredHandler::BuiltIn;
    }
    if gathered.iter().any(|(id, _)| *id == configured) {
        return ConfiguredHandler::Gathered(configured.to_owned());
    }
    ConfiguredHandler::Missing(configured.to_owned())
}

/// Registers each gathered handler factory (`(id, providing mod)` pairs), selects one and publishes the service through
/// `finish_gathering`. A duplicate or empty id, or a configured id no mod gathered, returns its
/// error before anything is selected, so the service stays uninitialized, refuses every query and is marked failed
/// (`node_policy` is `Refused`; it fails closed, never to the built-in handler). The error is logged here once, naming the id.
/// The node set must already be gathered. Side: server.
pub(crate) fn gather_handlers(
    service: &mut PermissionService,
    gathered: &[(&str, &str)],
    configured: &str,
) -> Result<(), PermissionError> {
    if let Err(error) = register_gathered(service, gathered) {
        service.mark_setup_failed();
        log::error!(
            "permission handlers were not gathered ({error}): no permission query is answered"
        );
        return Err(error);
    }
    let selected = match configured_handler(configured, gathered) {
        ConfiguredHandler::BuiltIn => None,
        ConfiguredHandler::Gathered(id) => Some(id),
        ConfiguredHandler::Missing(id) => {
            log::error!(
                "permission-handler \"{id}\" names no gathered handler (the mod is missing, disabled, failed to load, or the id is misspelled): no permission query is answered"
            );
            service.mark_setup_failed();
            return Err(PermissionError::InvalidInput);
        }
    };
    service.finish_gathering(selected.as_deref());
    Ok(())
}

fn register_gathered(
    service: &mut PermissionService,
    gathered: &[(&str, &str)],
) -> Result<(), PermissionError> {
    for (id, owner) in gathered {
        if id.is_empty() {
            return Err(PermissionError::InvalidInput);
        }
        let handler = ModPermissionHandler::new(id, owner);
        service.register_handler_factory(
            id,
            Box::new(
                move |_nodes: &[PermissionNode]| -> Box<dyn PermissionHandler> {
                    Box::new(handler)
                },
            ),
        )?;
    }
    Ok(())
}
