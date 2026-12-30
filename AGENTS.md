# dispatch-server

The Dispatch server: a team's always-on home that cannot read the team's
content. It is dispatch-core's blind home (phase 6) made multi-team and put
behind sign-in. The design is `docs/spec.md` in dispatch-core; this phase's
plan is `docs/plans/2026-11-12-server-phase-7-server.md` there. Decisions the
plan left open are in `docs/decision-notes.md`; what the core must change to
talk to this server is in `docs/core-changes.md`.

## Rules code alone will not tell you

- **The server never reads team content.** Tasks, sessions, run logs and
  everything else a team shares arrive sealed and leave sealed. Never add a
  feature that needs to open them; it belongs in a core.
- **Logs are a leak.** Never log params, sealed values, tokens, link secrets,
  cookies or query strings. Log method names, ids the server made, sizes and
  error kinds. `tests/it/ops.rs` and `tests/it/e2e.rs` search the log for
  each of them.
- **Each request is bound to one team by its sign-in.** A device token opens
  exactly one team's home; a team's home is its own directory. Never look a
  team up from a request's params.
- **Wire compatibility with the core.** `team.*` and `sealed.*` answer exactly
  as dispatch-core's blind home (`crates/dispatch-core/src/team/blind.rs`)
  does, because a core's link calls them unchanged.
- **Deciding code is separate from IO.** Seat standing, silence, rate limits
  and retention take values and return values.
- **A test first for each documented behavior**, named for what it proves.
- **Keep files small.** One concern per file; split before about 400 lines.
- **Write in blood.** In anything people see, write as little as possible and
  let the UI and design do the talking.
- **No lint suppressions.** Fix what clippy finds.
- **Tests never touch a real core or `~/.dispatch`.** Cores in tests get their
  own `DISPATCH_CORE_HOME` under `/tmp`; servers listen on 127.0.0.1 only.

## Working here

```bash
just check   # format check, clippy pedantic, tests: exactly what CI runs
just dev     # a local server on 127.0.0.1:8787 with the dev sign-in
```

dispatch-core must be checked out next to this repository
(`../dispatch-core`): its `kernel`, `sequence` and `keys` crates are path
dependencies until they are published, and the end-to-end test runs its
binary (`just core-bin` builds it).
