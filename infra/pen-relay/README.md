# pen-relay

The Pen relay as a Cloudflare Worker: one SQLite-backed Durable Object per node, using the WebSocket
Hibernation API. It forwards sealed Noise records between a node's uplink and its clients under
`packages/pen-protocol/CONTRACT.md`. It serves `/v1/node` and `/v1/client` only. `/v2/tunnel` answers 404,
which makes nodes use `/v1`. The relay with the multiplexed tunnel, entitlements, metering and webhooks is
`goat2-pen relay serve` (`crates/goat2-pen-relay`).

## Install

This folder is its own pnpm workspace, so the repository's lockfile does not include it. Run
`pnpm install` here. Every version is pinned exactly in `package.json`, and the Worker bundles no npm package.

## Dev

`pnpm run dev` starts `wrangler dev` on this directory. The timeouts default to the contract's values.
`wrangler dev --var AUTH_TIMEOUT_MS:300` (also `PENDING_TIMEOUT_MS`, `IDLE_TIMEOUT_MS`) lowers one for
testing, never above its default.

## Test

`pnpm test` runs the contract suite: most describe blocks start their own `wrangler dev` in a process
group and drive it with fake nodes and clients over a small raw WebSocket client, which can send close
codes a browser WebSocket refuses and reports a close code as soon as the close frame arrives. Under
`wrangler dev` the ProxyWorker in front of the Worker negotiates `permessage-deflate` itself, so the
compression check runs in `scripts/smoke.ts` against a deployed Worker.

## Deploy

`wrangler.jsonc` is a template without real names or ids. Copy it to `wrangler.deploy.jsonc` (gitignored),
fill in the Worker name and, for standby mode, the KV namespace, and publish with `pnpm run deploy` only: it
runs `scripts/check-public.ts` first, which a plain `wrangler deploy` skips. The check still expects the
archive and variable names of the release script this folder was first written for, so it refuses the output of
`pen/scripts/build.sh` until the two are aligned.

`node scripts/smoke.ts <url>` checks a deployed relay: `/healthz`, that the 101 carries no
`Sec-WebSocket-Extensions` when the dialer offers none, 1 MiB each way between a fresh node and a client with
SHA-256 comparison, and close latency. A standby Worker refuses it while its gate is closed.

## Standby mode

A standby Worker stays out of the way while the primary relay works. Every `/v1/*` and `/v2/*` request gets a
503 with `{"error":"standby_inactive","reason":...}` before any Durable Object is called, unless a state in KV
that is less than three minutes old says that the primary is down. Installers and `/healthz` always work.

A cron trigger probes `PRIMARY_HEALTHZ_URL` once a minute (5 s, no redirects, only 200 is healthy). Two failures
in a row open the gate, one healthy probe closes it. Caches delay either change by up to a minute.

While the gate is open, each minute adds `STANDBY_ESTIMATED_ROOMS` × 0.128 GB × 60 s to the month's estimate. At
`STANDBY_MONTHLY_GB_S_CAP` the gate closes until the next UTC month (`outage_budget_reached`), and Rooms close the
sockets they still hold with 1013 on their next alarm, within about 90 s. They also do that once the primary has
been back for five minutes, and when the state in KV has been missing, stale or unreadable for 10 to 15 minutes.

| Setting | Meaning |
|---|---|
| `STANDBY_GATE_ENABLED` | `false` is a normal relay. Any other value is standby mode. Unset, either of the next two settings turns standby mode on |
| `PRIMARY_HEALTHZ_URL` | The primary's health address |
| `STANDBY_STATE` | KV namespace binding that holds the state |
| `STANDBY_ESTIMATED_ROOMS` | Rooms assumed active at once, 500 by default. Raise it when more nodes can use this relay |
| `STANDBY_MONTHLY_GB_S_CAP` | 300000 by default. 0 keeps the gate closed |

To reset a used-up budget before the month ends, delete the key `standby-state` from the KV namespace. That also
forgets what the month has used. The gate opens again after two failed probes.

## What the relay sees

The relay never decrypts and never logs payloads, and Worker observability is off. It does see which
node ids accept uplinks, which addresses open client sessions to them and when, and the size and
timing of every record it forwards. It cannot read, forge, replay or splice records, because the Noise
layer authenticates both ends.

The Durable Object of each node id listed in the `TRAFFIC_NODES` secret keeps one `traffic` row: bytes
toward the node and from it and session counts, written at most once a minute and never an address.
