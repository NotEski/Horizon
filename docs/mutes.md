# Mutes

A dedicated server can mute players: a muted player's chat and message commands (`/msg`, `/tell`, `/w`,
`/me`, `/say`, `/teammsg`, `/tm`) reach nobody, and they read in red how long the mute lasts and why. Vanilla
has no mutes. LAN worlds and single player have none.

## The commands

Operators of level 3 (`/ban`'s level) run them; the console takes the same words without the slash. They are
in the command tree of operators of level 3 and above, so their clients complete them; other players don't see
them.

- `/mute <player> [duration] [reason]`: muted until `/unmute`, or for the duration when the word after the name
  is one (`/mute Steve 1h spam`).
- `/tempmute <player> <duration> [reason]`: muted for a duration such as `30s`, `10m`, `2h`, `1d` or `1w`.
- `/mutelist`: every mute in force, with who muted, how long is left and why.
- `/unmute <player>`: lifts it.

A player who is online is told at once. The player may be offline if the server has seen them.

Server mods mute too, with `player_mute_until`, and ask with `player_muted`. A mod never shortens a mute that
already lasts as long.

## The file

Mutes are kept in `chat-filter-mutes.json` beside `server.properties` and survive a restart (the name is from
the built-in filter that first wrote it):

```json
{"mutes": [{"uuid": "…", "name": "Steve", "until": 1795000000000, "by": "Alex", "reason": "spam"}]}
```

`until` is in milliseconds since 1970, `null` for until `/unmute`. `by` is the operator's name, `Server` (the
console) or a mod's id.

If the file can't be read (not valid JSON, say), the server starts with no mutes: it logs a warning, renames the
file to `chat-filter-mutes.json.broken` so the next mute doesn't write over it, and you can repair it and put it
back. An entry whose `uuid` isn't a uuid is dropped at load with a warning, and the next save leaves it out of
the file.

## Filtering chat

Horizon has no word filter of its own. To refuse slurs and spam in chat, signs and books, install the
`chat-guard` server mod from [horizon-mods](https://github.com/horizon-rust/horizon-mods), a native mod built
into the server ([native server export](hosting.md#native-server-export)). The old `[chat_filter]` section of `server.toml` does nothing: the server warns
about it at the start, and you can delete it. `logs/chat-filter.log` is no longer written.
