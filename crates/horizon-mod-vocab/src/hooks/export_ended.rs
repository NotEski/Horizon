//! The `export_ended` hook declaration read by the mod API generator.

pub trait Hooks {
    /// A mod-started video export ended. `frames` counts complete output frames.
    /// Heard once after `export_status` is terminal and `export.json` has been published
    /// or its publication has failed or been cancelled. A graceful stop reports `Finished`.
    /// Starting another export from this hook returns `Busy`.
    ///
    /// The event's fields are fixed on the wire (docs/modding/src/concepts/wire-types.md).
    #[hook(
        side = "client",
        contract = "listen",
        neoforge = "none (Horizon's video export)"
    )]
    fn export_ended();
}
