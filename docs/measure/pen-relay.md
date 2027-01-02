# R-0: GOAT v1 Pen relay bytes (method)

Status (2027-01-02): a record of the v1 measurement. Pen 2 is Rust now; the `pen/internal/` paths below are its former Go
source, in the repository history at `7ec6721dc39`.

How lane R-0 measures what crosses the GOAT v1 Pen relays, per kind of traffic and per day, so the owner can price the
stage C free limit and plan (PRD `mesh-design`, 채널과 요금). Lane
R-0, `docs/lanes/PART4.md`. v1 references are `path:line @ 916b5ccc1b2` (`goat-si/goat`); OpenCodex references are
`opencodex` at `5c350d0132`.

**Where the numbers are.** This public page holds the method, the sources and a synthetic example. The measured numbers
and the observations of the owner's machines live in PRD `part4/relay-measure`
(R-0 릴레이 바이트 실측, owner decision 2026-11-29), which the
sampler's `summarize` fills. The sampler records every 15 minutes on the OpenCodex Home.

## What is measured, and from where

| Kind (PRD channel) | Source on this Mac | v1 / OpenCodex code | State |
|---|---|---|---|
| `tcp`: OpenCodex Remote Link payload (model requests and responses) | `ocx link status --json`, per link `traffic` (`toHomeBytes`, `fromHomeBytes`, `epoch`, `generation`) | `opencodex src/link/traffic.ts:14-37,56-67`, requested by `src/cli/link.ts:378` | **recording** |
| All Pen streams of this node, per relay: ssh via `pen pipe` (Remote Link, GOAT remote, git, rsync), `pen forward`, sessions this node accepts | `pen ls --json` `relays24h` (every member and revoked key; rolling 24 h in 15 min buckets) | `apps/pen/internal/daemon/control.go:82-85,398-402`, `traffic.go:16-46`, `internal/traffic/window.go:13-17`, reporter `internal/cli/traffic.go:68-200` | **recorded** when the node's pen includes the counters (#3080) |
| Other ssh over Pen (not Remote Link) | not measured separately | - | Pen minus ocx would mix Pen stream bytes with OpenCodex body bytes and inherit the SIGHUP gap (Limits), so no such row is derived |
| Relay-wide totals (both relays) | the relays' own per-node counters (`apps/pen/internal/relayserver/traffic.go:11-30`, `infra/pen-relay/src/traffic.ts`) | - | **not available to this lane**: relay-side counts were not obtainable for this measurement; they matter for stage C (R-B) |
| `mesh` sync, `service goat2` session | do not exist in v1 (GOAT 2 channels) | - | - |

Path of each link: read from its running tunnel, never from ssh_config (which may have changed since the tunnel
started). The tunnel is the one `ssh -N` process whose arguments hold the link's `HostKeyAlias=<alias>` and its full
reverse forward `127.0.0.1:<tunnelPort>:127.0.0.1:<Home listener port>` (`src/link/ssh-argv.ts:112,165-166`; the remote
port alone is not unique, each Child picks its own). A
`pen pipe` child is **Pen relay** (Pen v1 has no direct path, `docs/internals/pen.md:155-170`); any other child (a
ProxyCommand or a ProxyJump ssh) is **other**; no child means ssh connected itself, and its established peer address
(`lsof`) gives **Tailscale direct** (100.64.0.0/10), **LAN** (other private address) or **other**. Client-initiated links,
links without a running tunnel, a tunnel that started during or after the status read (its counters may belong
to the tunnel it replaced) and ambiguous cases are **unknown**; other and unknown share one column. The counters
span the whole interval between two reads, so the tunnel process (pid and start, stored only as a hash) marks the
connection: an interval whose tunnel differs from the last accepted one is unknown (`route-changed`), and once a tunnel
shows another path it stays unknown (`path-unconfirmed`) until the tunnel changes.

## Method

`docs/measure/pen-relay-sample.py` (stdlib Python, no build):

- `sample` takes a lock, runs `ocx link status --json` and `pen ls --json` (loopback reads), one `ps`, and `lsof` only for a
  tunnel without a proxy child,
  and appends one JSON line to `~/.goat2-measure/pen-relay/samples-<UTC date>.jsonl` with the time of each read.
  A line holds hashed link labels (`L-` + 12 hex of SHA-256 of the link id), path kinds, link state, counters and relay labels (`seoul`, `worker`, `other`). It
  never holds ssh aliases, host names, addresses, process ids or other relay URLs.
- `install` copies the script next to the samples and loads the launchd agent `si.goat.goat2.r0-pen-relay-sample`
  (every 900 s, `Nice` 10, low-priority I/O, run at load). `uninstall` removes the agent and keeps the samples.
  `legend` prints each opaque label with its alias, on the sampling machine only.
- `summarize <report>` folds every sample into the table between the R0 markers of the given report (the private PRD page). Per link id, it takes the delta between two reads only when
  `epoch` and `generation` match (`src/link/traffic.ts:14-16`) and books it on the KST day of the later read. A new
  epoch or generation keeps its bytes when its `since` is after the previous read, marked `partial` because
  the old epoch's last bytes are lost; otherwise it becomes the new baseline and the day is marked `reset`. A counter that goes down under the same generation is ignored, the last
  valid baseline is kept, and the day is marked `regressed`. Coverage counts usable reads only: the Home's own book (`role` home, `toHomeSource` content-length), never
  the fallback rows `ocx link status` prints while the proxy is down (`src/cli/link.ts:278-283`); a gap of more
  than 30 min marks the day `gap`, a link missing from a later read marks it `link-missing`, growth of
  `toHomeUncounted` or `untrackedRequests` marks it `uncounted` (bytes are a lower bound), a link that appears between
  two reads has its first counters booked as unknown path (`link-new`), and a day without a usable delta shows `n/a`.
  The x30 column appears only for full days with no unknown-path bytes and none of these flags nor
  `partial`/`reset`/`regressed`. Pen `relays24h` is a rolling window,
  so each day shows its last reading per relay by Pen's own read time with the hours that window covers (`partial`
  under 24 h, e.g. after a daemon restart), or `none-reported` (no bytes in the window, or a build without counters: Pen omits the field in both
  cases, `apps/pen/internal/daemon/control.go:82-85`) / `unavailable` (daemon down).

Refresh the report with `python3 docs/measure/pen-relay-sample.py summarize <path-to-prd>/prd-src/part4/relay-measure.md` and commit it there.

## Limits

- The Home's book counts each request's declared Content-Length and each WebSocket message payload; a request body
  without a length goes to `toHomeUncounted` instead (`src/link/traffic.ts:31-37,56-67`). The `incomplete` lower bound
  applies to the Child's book. Neither counts HTTP headers, SSH, Noise, WebSocket framing or what the relay adds,
  so the bytes on the relay wire are somewhat higher.
- This Mac sees only the links it is Home for, and only its own Pen streams. Traffic between two other machines over
  the relay is not visible here, and the relay-wide numbers that would show it are missing (above).
- **v1 Pen loses the last report of an outbound ssh session.** OpenSSH ends its still-running ProxyCommand with SIGHUP
  ([sshconnect.c](https://github.com/openssh/openssh-portable/blob/V_10_5_P1/sshconnect.c#L304-L312)), but `pen pipe`
  stops only on SIGINT/SIGTERM (`apps/pen/internal/cli/pipe.go:161`), so the deferred `finish` (`pipe.go:210-212`,
  `internal/cli/traffic.go:131-146`) never sends its final report. On the dialing machine, ssh sessions shorter than
  the 2 min report interval (`traffic.go:21`) count nothing and longer ones lose their last stretch of under 2 min;
  the receiving daemon meters the sessions it accepts on its own (`apps/pen/internal/daemon/traffic.go:99-107`). Long-lived tunnels (Remote Link, GOAT) report every 2 min and lose little. Pen 2 must fix
  this (`docs/lanes/PART4.md` R-A).
  **Fixed in Pen 2** (R-A, 2026-11-30): `goat2-pen pipe` and `goat2-pen forward` stop on SIGHUP like SIGTERM
  (`pen/internal/cli/common.go` `sessionStopSignals`; a process started under nohup keeps ignoring it), so the final report goes out;
  `pen/internal/cli/pipe_hangup_unix_test.go` runs a pipe as a child, hangs it up mid-session (and under nohup, then SIGTERM) and checks both nodes' counts.
  The numbers above were measured on v1 Pen and keep the gap.
- Pen counters live in daemon memory (`docs/internals/pen.md:181-186`); `trafficSince` is the later of the daemon's
  start and 24 h before the read.
- Days with a short sampled span are partial; compare whole days only.

## Synthetic example

Made-up input (two days, three links: a busy relay link, a direct link and an idle relay link; on day 2 the busy link
reconnects over Tailscale after a route was added), run through `summarize`. No real machine or number is in it.

Samples: 192 from 2026-01-05 00:05 to 2026-01-06 23:50 KST; pen example. GB = 10^9 bytes. Days are KST; a day's bytes are the deltas whose later read falls in it, so a day whose sampled span is short is partial. Links are opaque labels (`legend` prints them on the sampling machine).

| Day (KST) | Sampled span (reads) | Remote Link payload via Pen relay: to Home | from Home | relay total | x30 (GB/month, full days only) | Direct total | Unknown path | Top relay links | Pen relays24h (read at) |
|---|---|---:|---:|---:|---:|---:|---:|---|---|
| 2026-01-05 | 00:05-23:50 (96) | 3.83 | 1.23 | 5.05 | 152 | 0.85 | 0.00 | L-000000aaaaaa 4.94, L-000000cccccc 0.11 | seoul 4.10; worker 0.30 (23:50, 24 h 00 min window) |
| 2026-01-06 | 00:05-23:50 (96) route-changed | 2.03 | 0.69 | 2.72 | - | 3.20 | 0.05 | L-000000aaaaaa 2.60, L-000000cccccc 0.12 | seoul 4.10; worker 0.30 (23:50, 24 h 00 min window) |
Day 2 shows the rules at work: the reconnect interval is `route-changed` and its bytes go to the unknown column, the
link's bytes after it count as direct, and the day gets no x30 projection.
