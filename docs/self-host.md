# Running a Dispatch server

A team runs its own server for free, at any size, with no license key. It is
the same binary as the hosted one at app.dispatch.foo: one process, one data
directory, no billing unless Stripe keys are set.

The server cannot read what your team shares. Everything a core sends it is
sealed with a team key that only your devices hold.

## One container, one volume

```bash
# From the directory that holds the dispatch-core and dispatch-server checkouts:
docker build -f dispatch-server/Dockerfile -t dispatch-server .
docker run -d --name dispatch -p 8080:8080 -v dispatch-data:/data \
  -e PUBLIC_URL=https://dispatch.example.com \
  -e GITHUB_CLIENT_ID=… -e GITHUB_CLIENT_SECRET=… \
  dispatch-server
```

Put TLS in front of it (Caddy, nginx, or your platform's edge) and forward
`https://dispatch.example.com` to port 8080, WebSockets included: cores link
over `wss://<host>/link`. Check it with `curl https://<host>/healthz`.

Without Docker: `cargo build --release --bin dispatch-server` and run
`dispatch-server serve` with the settings below.

## Settings

| Variable                                    | Meaning                                                                                                                  |
| ------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------ |
| `DATA_DIR`                                  | Where `accounts.db` and `teams/<team>/` live. `/data` in the image. Back this up.                                        |
| `BIND`, `PORT`                              | Listen address and port. The image uses `0.0.0.0:8080`; the default otherwise is `127.0.0.1:8080`.                       |
| `PUBLIC_URL`                                | The origin people and cores reach, such as `https://dispatch.example.com`. Sign-in redirects and links use it.           |
| `GITHUB_CLIENT_ID` / `GITHUB_CLIENT_SECRET` | A GitHub OAuth app. Its callback URL is `<PUBLIC_URL>/auth/github/callback`, scope `read:user`.                          |
| `LINEAR_CLIENT_ID` / `LINEAR_CLIENT_SECRET` | A Linear OAuth app (PKCE; the secret is optional). Redirect URI `<PUBLIC_URL>/auth/linear/callback`, scope `read`.        |
| `STRIPE_SECRET_KEY`, `STRIPE_PRICE_ID`, `STRIPE_WEBHOOK_SECRET` | Hosted billing only. Leave all unset to self-host: no billing, no seat limit.                         |
| `DISPATCH_FREE_SEATS`                       | The free team size, when billing is on: a team this big or smaller pays nothing, a bigger one pays for everyone. Default 0. |
| `DISPATCH_SILENCE_MS`                       | How long a device may be quiet before the team's line marks it silent. Default 120000 (two minutes).                     |
| `DISPATCH_DEV_LOGIN`                        | `1` offers a sign-in that asks no provider, for trying it locally. Ignored when `PUBLIC_URL` is `https://`.              |

Set at least one sign-in provider; without one, nobody can sign in.

## Linking a core

On the team's page the server shows the exact commands. In short:

```bash
dispatch-server login --server https://dispatch.example.com --token-file ~/.config/dispatch-server/<team>.token
dispatch-core machine add team --command dispatch-server --command bridge \
  --command --server --command https://dispatch.example.com \
  --command --token-file --command ~/.config/dispatch-server/<team>.token
dispatch-core team found --machine team --name <you>     # the first person
dispatch-core team join '<link from a teammate>' --name <you>   # everyone else
```

## Moving a team here from another server

An admin exports the team on its old server (the team page's "Export the
team's sealed data"); the file stays sealed. On the new server:

```bash
DATA_DIR=/data PUBLIC_URL=https://dispatch.example.com dispatch-server import --file team.json
```

It prints an invite link. Open it signed in to become the team's admin, then
sign each core in again (`dispatch-server login`) and point its machine at the
new server. The board, the device list and the keys' envelopes carry over.

## Backups

```bash
DATA_DIR=/data dispatch-server backup --out /backups/2026-11-12
```

copies every database while the server keeps serving. To restore, stop the
server and start it with `DATA_DIR` pointing at the copy. A backup holds only
sealed data, account rows and hashes of tokens.
