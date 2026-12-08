//! The `replace_vanilla_commands` hook: declarations the mod API generator reads (see `hooks/mod.rs`).

pub trait Hooks {
    /// The vanilla root commands a dedicated server's mod takes over: push the root names
    /// (`ban`, `kick`, `pardon`...; no slash). Asked with `register_commands`, on a dedicated
    /// server only. The vanilla command is then gone from that server: your `register_commands`
    /// usages of the root go in every player's tree instead, the parsed command reaches
    /// `run_mod_command` (yours only), and so does the same line typed at the console or RCON, or
    /// run through `run_command`. Push only the roots you register usages for: a root with
    /// none has no command at all. A LAN host and single player keep vanilla's.
    /// When two mods push the same root, `command-override.<root>=<mod id>` in
    /// `server.properties` names the one that gets it, and the other's usages of it are left out;
    /// without that line the server refuses to start, naming both. A root vanilla doesn't have
    /// is ignored: register it as any command.
    #[hook(
        side = "server",
        contract = "collect",
        out = "roots",
        answered_by = "mod",
        neoforge = "none (a NeoForge mod removes the root from the dispatcher in RegisterCommandsEvent and registers its own)",
        paper = "none (a plugin's command of the same name wins on Paper)"
    )]
    fn replace_vanilla_commands();
}
