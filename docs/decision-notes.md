# Decisions the plan did not make

Phase 7, built 2026-11-11/12. Each note says what was decided and why; any of
them can be revisited.

## Shape

- **One directory per team, not one file.** `teams/<team>/` holds `team.db`
  (device list, envelopes, invites, snapshots, run logs), `line.db` (the
  clear facts) and `logs/<project>.db` (one per sealed project). The
  `sequence` crate's `Sequencer` owns its own database file, so the logs
  cannot share `team.db`. Export and delete still take a team whole.
- **One crate, `dispatch-server`, a library plus a binary**, so the
  integration tests run the server in process. Split it when a part grows.
- **Each team's home is a `kernel::Kernel`** over `team.db` with dispatch-core's
  blind-home methods. A device calls them as `Tier::Session(<device row>)`,
  so the kernel's operator-only methods (`core.stop`, `events.subscribe`)
  are refused; the link answers `core.status` and `machine.whoami` itself.
- **Pushes are notifications, not `events.subscribe`.** `sealed.lined`,
  `line.added` and `runlog.appended` go to every connection of the team; the
  core's pipe already skips notifications.
- **One key team per account team.** The first `team.host` on a team's home
  founds it; a second is refused.

## The link

- **The device token rides in `Authorization: Bearer` on the WebSocket
  upgrade**, is checked again on every message, and a signed-out device's
  connection is closed at once.
- **TLS is terminated in front of the server** (Railway's edge, or a proxy
  when self-hosting); the server listens on plain HTTP.
- **A bridge program until the core speaks WebSocket**
  (`dispatch-server bridge`, with `dispatch-server login` for the token), so
  today's core links without any change.
- **Limits:** a WebSocket message is at most 8 MiB (a sealed snapshot is the
  largest); a connection sends 50 messages a second, 200 at once, and each
  change in a `sealed.submitMany` counts as a message (so a call holds at most
  200, and is no way round the limit); an HTTP body is at most 1 MiB; one address may call the sign-in, device, invite and
  webhook paths 10 times a second, 60 at once. `DISPATCH_TRUST_PROXY=1`
  takes the address from `X-Forwarded-For` (set it behind Railway's edge, or
  every request shares one address).

## What the server checks

- **Membership and signatures.** `sealed.submit` (and each change in a
  `sealed.submitMany`), `sealed.putSnapshot` and
  `runlog.append` must be signed by a device on the team's verified current
  device list; a snapshot cannot claim a position past the log's end. The
  server cannot open anything; it checks what it can so it stores no junk and
  a removed device stops at the server, not only at every core.
- **Which account device holds which key device** is bound only on proof:
  founding (`team.host`), a device admitting itself with an invite
  credential, or a signed answer to the connection's own challenge
  (`link.challenge` / `link.prove`). Uploading a signed change binds nothing,
  because any member can relay one. This is what lets `member.removed` name
  the key devices to drop.

## Liveness and the line

- **Facts go in a separate clear line per team** (`line.hello`), not a
  project's sealed log, because today's core opens every entry of that log as
  sealed (`docs/core-changes.md` §4).
- **Silent means two minutes without a message.** A core polls every second,
  so any message counts. Each device is reported silent once and connected
  once when it speaks again. The sweep looks every quarter of the limit
  (between 0.25 and 5 seconds).
- **Removing a member writes `member.removed`** naming its key devices, and a
  signed-out device writes `device.revoked`. The new key epoch is a core's to
  start (the server holds no key).

## The lead (phase 12)

- **The server advises; the line decides.** A core reports in the clear
  whether its Overseer is willing (`presence.willing {team, willing}`), held
  against the key device its connection proved with `link.prove` (refused
  until then). The server names one connected, willing key device per key
  team and writes `lead.named {team, device, previous}` in the clear line
  whenever the choice changes, `device: null` when nobody may lead. The
  named core writes `Lead` into each sealed project itself, compare-and-set.
- **Willingness lives in memory**, beside presence: a restarted server knows
  nobody is willing until each core says so again on its new connection.
  The last naming is read back from the line when a home opens, so a
  restart does not name the same device twice.
- **Order of preference is strict, not sticky.** The lead is always the best
  eligible device now: an admin's "Lead first" puts a device at the head
  (`devices.lead_rank`; the latest put first leads), the rest follow in the
  order they signed in. A preferred core that comes back takes the lead
  back, which is what a team running an always-on core first wants.
- **Handover takes the silence limit plus one sweep tick** (two minutes and
  at most five seconds), because it reuses silence: a dropped WebSocket
  alone does not move the lead, so a reconnecting laptop does not churn it.
  The sweep reviews every open team each tick, so an admin's change or a
  signed-out device is followed within a tick; a willing report, a proof or
  a reconnection is followed at once.

## Storage

- **Run logs:** `runlog.append` / `runlog.read`, sealed chunks per run id,
  deleted after 30 days by an hourly sweep.
- **`secure_delete` is on** for every team database, so a taken invite or an
  expired run log is overwritten. Old page images can survive in SQLite's
  write-ahead log until it is checkpointed and reused; everything in them is
  sealed anyway.
- **Export is one JSON bundle** (format 1): every sealed row and log entry,
  and the clear line. It leaves out which account device holds which key
  device, because accounts and tokens do not move. `dispatch-server import`
  loads a bundle into a fresh data directory and prints an admin invite.
- **Backups are `VACUUM INTO` copies** of every database, taken while
  serving (`dispatch-server backup --out <dir>`). Restoring is starting the
  server on the copy.

## Accounts and the website

- **Sign-in methods are rows in `identities`** (provider, subject), not a
  column per provider, so a third provider is no migration. Accounts are never
  merged: linking an identity another account holds is refused, naming it.
- **Handles** come from the first sign-in's login and are never handed on
  while the account lives. Deleting an account frees its handle and its
  provider ids: the same GitHub or Linear account signs up afresh as a new
  account. Invites and teams that named a deleted account name `deleted`.
- **Two invite links.** The website's link makes someone a member on the
  server; the core's `team invite` link carries the key after `#`, which the
  server never sees. No page script reads the key from a URL, because no code
  from the host may handle a key. The team page says so.
- **Membership invites** work once, for seven days. A team keeps at least
  one admin: its only admin cannot leave or delete their account, and an
  admin can make another member an admin to hand over.
- **Self-service** is on the website and in a small JSON API authenticated
  with a device token (`POST /api/team/leave` leaves that token's team only,
  `POST /api/account/delete` with `{"confirm": "<handle>"}`,
  `GET /api/account/export`). A person's export holds their account rows and
  the line's facts about their devices and their removal; lead facts are the
  team's and are left out.
- **The terms and privacy policy are served as written** (`/terms`,
  `/privacy`, from `docs/legal/` at build time), and the sign-in page says
  signing in accepts them.
- **An hourly sweep deletes expired web sessions and device sign-in codes**,
  nothing else.
- **No JavaScript.** Forms post; cookies are `HttpOnly`, `SameSite=Lax`, and
  `Secure` over https; a cross-site post is refused by its `Origin` or
  `Sec-Fetch-Site` header.
- **A dev sign-in** (`DISPATCH_DEV_LOGIN=1`) asks no provider, for local use
  and the end-to-end test. It is ignored when `PUBLIC_URL` is https.
- **Sign-in tokens from GitHub and Linear are dropped** as soon as the
  identity is read (Linear's is revoked); the server keeps only the
  provider's user id and login.

## Seats and payment

- **Seats are the subscription's quantity** (plus `DISPATCH_FREE_SEATS`,
  default 0); members are what a team uses. The quantity follows the member
  count as people join and leave, prorated.
- **A team within the free size pays for no seats.** It is not offered
  Checkout. A subscribed team that shrinks to it has its quantity set to 0
  instead of being cancelled, so it keeps its subscription and price and is
  charged for every member again if it grows. Stripe's docs do not say what
  a quantity of 0 does; check it in a Stripe sandbox before relying on it.
- **The terms are linked where people pay:** beside the button on the team's
  page, and above Stripe's pay button (`custom_text[submit][message]`).
- **Told, then paused, never deleted.** Past its seats or after a failed
  payment a team is told on its page and through `server.standing`; after 14
  days its cores can still read, export and change the device list, but
  `sealed.create`, `sealed.submit`, `sealed.submitMany`, `sealed.putSnapshot`,
  `runlog.append` and `team.putInvite` are refused until it pays. A new team
  past its free seats gets the same 14 days to subscribe.
- **Stripe** through Checkout (subscription mode, `client_reference_id` and
  `subscription_data[metadata][team]` set to the team), the billing portal,
  and `POST /v1/subscriptions/<id>` with `items[0][quantity]` and
  `proration_behavior=create_prorations`; `DELETE /v1/subscriptions/<id>`
  when a team is deleted. Webhooks followed:
  `checkout.session.completed`, `customer.subscription.created`,
  `.updated`, `.deleted`; signatures checked with a five-minute window.
- **Deleting a team cancels its subscription first,** at once, then notes
  it cancelled, then deletes the team's rows and directory. If Stripe
  refuses, nothing is deleted; a retry after a later failure does not cancel
  twice. The `.deleted` webhook that follows finds no team and is ignored.
- **Self-hosted means no Stripe keys:** no billing, no seat limit, no notice.

## Operations

- **The log is a small logger of its own** that takes only `Field` values:
  words the server chose, ids it made, numbers and error kinds. Request
  paths that carry a secret (`/join/<token>`) are cut; queries are never
  logged; unknown method names are logged as `unknown`.
- **The container** builds from the directory holding both checkouts (the
  core's crates are path dependencies) and runs as an unprivileged user with
  one volume at `/data`. Its base images are pinned by tag, not digest. It
  was not built here: no Docker daemon was running.

## Not verified

- The real GitHub, Linear and Stripe clients were written from their
  documentation and never called (no apps or keys exist yet).
- Whether one process with a directory per team is enough at the hosted
  scale; a dedicated instance per large team is the same binary.
- The container image (above).
