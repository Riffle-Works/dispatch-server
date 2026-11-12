# What dispatch-core must change to talk to this server

Today's core links to the server unchanged, through `dispatch-server bridge`
(`machine add <name> --command dispatch-server --command bridge …`): the
end-to-end test runs exactly that. These changes make the server a
first-class home and finish what the phase 7 done-check names. None was made
here; dispatch-core is another team's repository.

## 1. A WebSocket transport with a device token (replaces the bridge)

`crates/dispatch-core/src/links/pipe.rs` gains a second kind of pipe with the
same `call(method, params)`:

- `Pipe::open_ws(url, token)`: connect to `wss://<host>/link` (rustls with the
  webpki roots, as `tokio-tungstenite`'s `rustls-tls-webpki-roots`), with the
  header `Authorization: Bearer <device token>`. Each request is one text
  frame; each answer is one text frame. Skip frames without the request's
  `id` (notifications), exactly as `Pipe::call` skips lines today.
- A `401` on the upgrade means the device was signed out or removed: report
  it as `down` with "sign this core in again", and back off as now.
- `machine.add` takes `--server <https url>` (instead of `--command` or
  `--target`) and stores `{"server": url}` in the machine's `command`
  column; `worker::run` opens `Pipe::open_ws` for it. The token is read from
  the core's private state at open time, never stored in the machines table.

## 2. Device sign-in in the core

`dispatch-core server login <https url>`: `POST /api/device/code {client}`,
print `verificationUri?code=<userCode>` and the code, poll
`POST /api/device/token {deviceCode}` every `interval` seconds until
`status` is `ok` (then `token`, `device`, `team`), `denied` or `expired`.
Keep the token as a `0600` file in `<state>/keys/server-<host>.token`
(`platform::write_private_file`). It is a bearer secret: never in the API,
the database or the log.

## 3. Prove which key device the connection holds

After the pipe opens to a server (and after `team.found`, `team.join` or
`team.recover` on it), call:

```text
link.challenge {}            → { nonce, accountDevice, team, expiresMs }
link.prove { device, sig }   → { bound: device }
```

where `sig = device_keys.sign(keys::message("dispatch-server/prove-device/v1",
[nonce, accountDevice, team]))` with this core's device keys and `device` is
its key device id. The server binds the key device to the signed-in account
device only after verifying `sig` against that device's key on the verified
device list; the nonce is single-use and lasts five minutes. Without it the
server still binds the founder (`team.host`) and a device that admits itself
with an invite credential, but not a device a member admitted or a recovered
one, so removing that member could not name it.

## 4. Read the team's clear line

`line.hello {after}` returns the facts the server wrote in the clear, as
`sequence::Entry` values whose `command` is one of:

| `kind`             | Fields                                    | What a core does                                                                                         |
| ------------------ | ----------------------------------------- | -------------------------------------------------------------------------------------------------------- |
| `device.connected` | `accountDevice`, `devices` (key ids)      | Clears a stall of that device's sessions.                                                                |
| `device.silent`    | `accountDevice`, `devices`, `lastSeenMs`  | Marks that device's sessions `stalled` at the entry's `atMs`; their claims lapse 15 minutes later.        |
| `member.removed`   | `user`, `devices`                         | Any remaining member device runs `team.remove` for each listed key device (a new epoch without them).    |
| `device.revoked`   | `accountDevice`, `devices`                | The same, for one device.                                                                                 |
| `lead.named`       | `device` (key id or null), `previous`     | Recorded. The named core, if willing, writes `Lead` into the team's sealed projects (compare-and-set).   |

The server announces new facts with a `line.added {n}` notification and new
sealed entries with `sealed.lined {project, n}`; a core can pull at once
instead of waiting for its one-second poll. Today's core ignores both.

The facts live in their own line, not in a project's sealed log, because
today's `links/sealed.rs` opens every entry of a project's log as sealed and
would fail on a clear one. Phase 12's lead did not need a fact ordered among
a project's sealed changes: the server names the lead in this line, and the
named core orders it itself by writing a sealed `Lead` into each project.
Before naming, a core reports `presence.willing {team, willing}` on a
connection that proved its key device.

## 5. Sessions on the line (the done-check's "see each other's sessions")

The server needs no change for this: it lines up and stores whatever sealed
values a core sends. The core must seal its session records (status, holder,
machine) into the team's line, for example as `home` commands in a sealed
project per team or in each shared project's log, and apply other devices'
records to its session list. Phase 7's end-to-end test proves the board and
claims; sessions follow the moment the core sends them.

## 6. Sealed run logs

`runlog.append {run, sealed}` adds one sealed chunk (returns `n`);
`runlog.read {run, after}` returns `{n, sealed, atMs}` entries, 500 at a
time. `run` is `[A-Za-z0-9_-]{1,64}`. Seal each chunk with the team key like a
change (`header.team` the team, `header.project` the run id); the server
checks the sender's signature against the device list and keeps chunks 30
days. `runlog.appended {run, n}` announces each one.

## 7. What the server now refuses

- `sealed.submit`, `sealed.putSnapshot` and `runlog.append` from a key device
  not on the team's current device list, or whose signature does not verify:
  `forbidden`. A removed device's core should stop retrying and say so,
  instead of retrying its outbox every second.
- `sealed.putSnapshot` at a position past the log's last entry:
  `invalid_params`.
- Content writes while the team's hosted service is paused for payment
  (`forbidden`, with "nothing was deleted"). `server.standing {}` returns
  `{state: selfHosted | ok | notice | paused, …}` so a core can show it.

## 8. In the `keys` crate

Export `seal::verify_sender(sealed, sender) -> Result<(), KeyError>` (the
signature check `open` does first, without the key). The server rebuilds the
signed bytes (`dispatch/change/v1`, `dispatch/change-sig/v1`) itself in
`src/home/verify.rs` today; a change to that format in `keys` would silently
break it.

## 9. Publish `kernel`, `sequence` and `keys`

This repository uses them as path dependencies on `../dispatch-core`. Once
published, `Cargo.toml`'s `[workspace.dependencies]` become version
requirements and CI no longer checks dispatch-core out.
