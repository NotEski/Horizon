# Mutes and temporary bans

Horizon has no mutes and no `/tempban`: vanilla has neither, and on a dedicated server they come from the
`punishments` server mod in [horizon-mods](https://github.com/horizon-rust/horizon-mods), a native mod built
into the server ([native server export](hosting.md#native-server-export)). LAN worlds and single player have
neither.

## Data from the built-in commands

Horizon used to have `/mute`, `/tempmute`, `/mutelist`, `/unmute`, `/tempban` and `/tempbanlist`. What they
wrote stays in the server folder for `punishments` to import:

- `chat-filter-mutes.json`, beside `server.properties`: the mutes. Nobody in it is muted without the mod.
- `banned-players.json`: temporary bans are ordinary vanilla entries with `expires` set. They still keep their
  players out and end on time without the mod, `banlist` shows them and `pardon` lifts them.

While either is there and the mod isn't installed, the server warns about it at each start.

## Server mods

A server mod can ban a player for a time with `player_ban_until`, which writes such an entry under the mod's
id. The event stream (`GET /api/v1/events`) gets a `ban` event with `reason`, `by` and `until`.

If the file can't be read (not valid JSON, say), the server starts with no mutes: it logs a warning, renames the
file to `chat-filter-mutes.json.broken` so the next mute doesn't write over it, and you can repair it and put it
back. An entry whose `uuid` isn't a uuid is dropped at load with a warning, and the next save leaves it out of
the file.

## Filtering chat

Horizon has no word filter of its own. To refuse slurs and spam in chat, signs and books, install the
`chat-guard` server mod from [horizon-mods](https://github.com/horizon-rust/horizon-mods), a native mod built
into the server ([native server export](hosting.md#native-server-export)). The old `[chat_filter]` section of `server.toml` does nothing: the server warns
about it at the start, and you can delete it. `logs/chat-filter.log` is no longer written.
