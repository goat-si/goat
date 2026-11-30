# Mesh startup baseline

baseline: eager linking (R-D wanted set not landed)

Each run uses N other peers (21 or 201 total hosts), one real host, local fake Pen, no relay. Times to sync are sampled by polling. The ready sample precedes the Pen links in these runs.

| Peers | Run | Sample | Lines | Subscriptions | Probes | Dials | Whole-run max slots | All synced (ms) |
|---:|---:|---|---:|---:|---:|---:|---:|---:|
| 20 | 1 | host ready (informational; precedes linking) | 0 | 0 | 0 | 0 | 4 | 566 |
| 20 | 1 | plus10s | 20 | 20 | 20 | 40 | 4 | 566 |
| 20 | 1 | plus60s | 20 | 20 | 20 | 40 | 4 | 566 |
| 20 | 2 | host ready (informational; precedes linking) | 0 | 0 | 0 | 0 | 4 | 571 |
| 20 | 2 | plus10s | 20 | 20 | 20 | 40 | 4 | 571 |
| 20 | 2 | plus60s | 20 | 20 | 20 | 40 | 4 | 571 |
| 20 | 3 | host ready (informational; precedes linking) | 0 | 0 | 0 | 0 | 4 | 3245 |
| 20 | 3 | plus10s | 20 | 20 | 20 | 40 | 4 | 3245 |
| 20 | 3 | plus60s | 20 | 20 | 20 | 40 | 4 | 3245 |
| 200 | 1 | host ready (informational; precedes linking) | 0 | 0 | 0 | 0 | 4 | 4421 |
| 200 | 1 | plus10s | 200 | 200 | 200 | 400 | 4 | 4421 |
| 200 | 1 | plus60s | 200 | 200 | 200 | 400 | 4 | 4421 |
| 200 | 2 | host ready (informational; precedes linking) | 0 | 0 | 0 | 0 | 4 | 8272 |
| 200 | 2 | plus10s | 200 | 200 | 200 | 400 | 4 | 8272 |
| 200 | 2 | plus60s | 200 | 200 | 200 | 400 | 4 | 8272 |
| 200 | 3 | host ready (informational; precedes linking) | 0 | 0 | 0 | 0 | 4 | 3850 |
| 200 | 3 | plus10s | 200 | 200 | 200 | 400 | 4 | 3850 |
| 200 | 3 | plus60s | 200 | 200 | 200 | 400 | 4 | 3850 |

The host-ready rows are informational: host ready precedes linking in these runs, so they are not R1 gates. Both R1 zero-line and zero-subscription gates, counted cumulatively through +60 seconds, are **EXPECTED-FAIL** in all six runs. The slot maximum is the maximum observed over the whole run, repeated in each row; its ready-row value is not a ready-time dial count. These are measured observations, not relay round trips.

Lidge's pre-run one-minute load ranged from 14 to 36 on 16 cores. The all-synced times of 566 ms to 8.3 s are noisy observations, not a performance budget.

Pre-run uptime and load:

- 20 peers, run 1: 02:36:34 up 22 days,  2:53, 15 users,  load average: 14.36, 12.21, 8.30
- 20 peers, run 2: 02:40:43 up 22 days,  2:57, 15 users,  load average: 17.78, 18.31, 11.89
- 20 peers, run 3: 02:41:48 up 22 days,  2:58, 17 users,  load average: 20.56, 18.25, 12.26
- 200 peers, run 1: 02:37:36 up 22 days,  2:54, 14 users,  load average: 20.46, 13.86, 9.08
- 200 peers, run 2: 02:38:38 up 22 days,  2:55, 15 users,  load average: 36.47, 18.58, 10.97
- 200 peers, run 3: 02:39:39 up 22 days,  2:56, 15 users,  load average: 24.15, 18.85, 11.58

Each run required a working Pen control session and every peer to sync. The JSON has sampling delays and incomplete/failed stream counters. No real relay, physical-network line, or relay round trip was measured.


## Real Pen and relaytest

Three host runs and one Pen-only floor per N on lidge, with N other members, one relay, empty cards, and the SID instrumentation from 9268918dd67. Host runs use real goat2-host and goat2-pen; each fake member has its own stable remote listener. `ready` is informational and precedes linking. Events are counted cumulatively at each sample.

| N | Run | Sample | Relay messages | Relay pairs | Pen mesh open / closed | Service open / closed | Live lines | Probes | Card subscriptions | Max dial slots |
|---:|---|---|---:|---:|---:|---:|---:|---:|---:|---:|
| 20 | 1 | ready | 201 | 60 | 20 / 20 | 0 / 0 | 0 | 0 | 0 | 4 |
| 20 | 1 | plus10s | 533 | 180 | 20 / 20 | 40 / 20 | 20 | 20 | 20 | 4 |
| 20 | 1 | plus60s | 595 | 180 | 20 / 20 | 40 / 20 | 20 | 20 | 20 | 4 |
| 20 | 2 | ready | 202 | 60 | 20 / 20 | 0 / 0 | 0 | 0 | 0 | 4 |
| 20 | 2 | plus10s | 560 | 180 | 20 / 20 | 40 / 20 | 20 | 20 | 20 | 4 |
| 20 | 2 | plus60s | 622 | 180 | 20 / 20 | 40 / 20 | 20 | 20 | 20 | 4 |
| 20 | 3 | ready | 202 | 60 | 20 / 20 | 0 / 0 | 0 | 0 | 0 | 4 |
| 20 | 3 | plus10s | 540 | 180 | 20 / 20 | 40 / 20 | 20 | 20 | 20 | 4 |
| 20 | 3 | plus60s | 602 | 180 | 20 / 20 | 40 / 20 | 20 | 20 | 20 | 4 |
| 20 | floor | ready | 202 | 60 | 20 / 20 | 0 / 0 | 0 | 0 | 0 | — |
| 20 | floor | plus10s | 202 | 60 | 20 / 20 | 0 / 0 | 0 | 0 | 0 | — |
| 20 | floor | plus60s | 244 | 60 | 20 / 20 | 0 / 0 | 0 | 0 | 0 | — |
| 200 | 1 | ready | 1519 | 439 | 200 / 39 | 0 / 0 | 0 | 0 | 0 | 4 |
| 200 | 1 | plus10s | 3999 | 1200 | 200 / 200 | 200 / 200 | 0 | 200 | 0 | 4 |
| 200 | 1 | plus60s | 5995 | 1800 | 200 / 200 | 400 / 200 | 200 | 200 | 200 | 4 |
| 200 | 2 | ready | 1483 | 427 | 200 / 27 | 0 / 0 | 0 | 0 | 0 | 0 |
| 200 | 2 | plus10s | 3996 | 1200 | 200 / 200 | 200 / 200 | 0 | 200 | 0 | 4 |
| 200 | 2 | plus60s | 5995 | 1800 | 200 / 200 | 400 / 200 | 200 | 200 | 200 | 4 |
| 200 | 3 | ready | 1444 | 414 | 200 / 14 | 0 / 0 | 0 | 0 | 0 | 4 |
| 200 | 3 | plus10s | 3995 | 1200 | 200 / 200 | 200 / 200 | 0 | 200 | 0 | 4 |
| 200 | 3 | plus60s | 5993 | 1800 | 200 / 200 | 400 / 200 | 200 | 200 | 200 | 4 |
| 200 | floor | ready | 443 | 21 | 0 / 0 | 0 / 0 | 0 | 0 | 0 | — |
| 200 | floor | plus10s | 2002 | 600 | 200 / 200 | 0 / 0 | 0 | 0 | 0 | — |
| 200 | floor | plus60s | 2403 | 600 | 200 / 200 | 0 / 0 | 0 | 0 | 0 | — |

The service counts include only authenticated `goat2` streams from the observed node; a live card link has not closed at +60 seconds. Close results and failed or incomplete streams are recorded in the JSON. Relay session counts include Pen mesh sync and host service streams. Each Pen-only run measures the mesh-sync floor without a host. Subtracting that separate run estimates host cost but also includes timing and control-traffic differences: at +60 seconds the message differences are 351, 378 and 358 for N=20, and 3,592, 3,592 and 3,590 for N=200; the transition differences are 120 and 1,200 respectively in each run.

| N | Run | Members ready (ms) | Host ready (ms) | All synced (ms) | Pre-run uptime and load |
|---:|---|---:|---:|---:|---|
| 20 | 1 | 154 | 149 | 699 | 03:17:02 up 22 days,  3:33, 14 users,  load average: 2.69, 8.01, 13.85 |
| 20 | 2 | 50 | 34 | 351 | 03:18:09 up 22 days,  3:34, 14 users,  load average: 5.84, 8.22, 13.52 |
| 20 | 3 | 50 | 61 | 393 | 03:19:10 up 22 days,  3:35, 15 users,  load average: 5.25, 7.52, 12.94 |
| 20 | floor | 50 | — | — | 03:20:11 up 22 days,  3:36, 14 users,  load average: 4.44, 6.77, 12.34 |
| 200 | 1 | 150 | 46 | 31429 | 03:21:11 up 22 days,  3:37, 14 users,  load average: 1.88, 5.62, 11.60 |
| 200 | 2 | 150 | 46 | 31382 | 03:22:13 up 22 days,  3:38, 14 users,  load average: 1.46, 4.77, 10.90 |
| 200 | 3 | 150 | 51 | 31439 | 03:23:14 up 22 days,  3:39, 14 users,  load average: 4.59, 4.97, 10.57 |
| 200 | floor | 150 | — | — | 03:24:15 up 22 days,  3:40, 15 users,  load average: 2.55, 4.28, 9.98 |

Both cumulative R1 zero-peer-line and zero-card-subscription gates are **EXPECTED-FAIL** in all six host runs. Peak dial slots are the cumulative debug maximum observed by each sample. The harness and baseline validation checked the exact expected machine IDs and all members synced; the member mapping, per-member caught-up timestamps, per-member message totals and bounds, per-session SID counts, close results and sample delays are in [RESULT.json](RESULT.json).

A relay pair here is one client-to-node change among data/open messages in the same `(node, sid)`, after collapsing consecutive messages from the same direction; the JSON also records both direction-change counts. SID zero auth and control messages are separate. This convention counts wire direction changes rather than decoding encrypted request semantics. At the remote, `subscribe_cards` followed by `cards_caught_up` is one application exchange after `mesh_hello`, excluding handshakes. The handshake-inclusive end-to-end exchange count remains **NOT MEASURED**: TCP handshakes are not logged, and service-open events do not carry SID, so simultaneous sessions cannot always be attributed to the probe or card link. The per-member message bound spans host start to caught-up and includes unrelated same-node traffic; it is not an RTT count. Times use relay start wall time plus monotonic offsets, and debug-state reads can lag the sample cutoff.

## After 2829edcba0d

Real Pen and relaytest on lidge, same local topology and +60 s cutoff as above. Fresh bindings except seeded runs; Pen-only runs are separate floors. Messages and transitions include Pen mesh sync and control traffic. Client-to-node transitions count changes of wire direction, not semantic RTTs. Per-member SID, both transition directions, message counts and load are in [RESULT.json](RESULT.json). Remote stream matching uses a 2 ms allowance for independent timestamp truncation and leaves overlaps unattributed; all streams in these runs were attributable.

| Run | All synced ms | Service open / close | Probe / link SIDs | Relay messages | Relay transitions | Max dials | Ended / reopens |
|---|---:|---:|---:|---:|---:|---:|---:|
| n20-1 | 755 | 40 / 20 | 20 / 20 | 590 | 180 | 4 | 0 / 0 |
| n20-2 | 389 | 40 / 20 | 20 / 20 | 617 | 180 | 4 | 0 / 0 |
| n20-3 | 721 | 40 / 20 | 20 / 20 | 595 | 180 | 4 | 0 / 0 |
| n20-floor | — | 0 / 0 | 0 / 0 | 243 | 60 | — | 0 / 0 |
| n200-1 | 4721 | 400 / 200 | 200 / 200 | 6165 | 1800 | 4 | 0 / 1 |
| n200-2 | 2585 | 400 / 200 | 200 / 200 | 6203 | 1800 | 4 | 0 / 1 |
| n200-3 | 4072 | 400 / 200 | 200 / 200 | 6081 | 1800 | 4 | 0 / 1 |
| n200-floor | — | 0 / 0 | 0 / 0 | 2404 | 600 | — | 0 / 0 |
| n200-seed1 | 1600 | 200 / 0 | 0 / 200 | 4197 | 1200 | 4 | 0 / 1 |
| n200-seed2 | 1359 | 200 / 0 | 0 / 200 | 4200 | 1200 | 4 | 0 / 1 |

The per-session wire totals are: messages and client-to-node transitions, probe then link. Floors have no host service sessions.

| Run | Probe messages / transitions | Link messages / transitions |
|---|---:|---:|
| n20-1 | 183 / 60 | 164 / 60 |
| n20-2 | 195 / 60 | 178 / 60 |
| n20-3 | 187 / 60 | 165 / 60 |
| n20-floor | 0 / 0 | 0 / 0 |
| n200-1 | 1998 / 600 | 1763 / 600 |
| n200-2 | 2002 / 600 | 1797 / 600 |
| n200-3 | 1956 / 600 | 1724 / 600 |
| n200-floor | 0 / 0 | 0 / 0 |
| n200-seed1 | 0 / 0 | 1794 / 600 |
| n200-seed2 | 0 / 0 | 1796 / 600 |

Pre-run uptime/load (one-minute, five-minute and fifteen-minute load averages):

- n20-1: 04:10:17 up 22 days,  4:26, 14 users,  load average: 26.24, 14.45, 10.92
- n20-2: 04:11:18 up 22 days,  4:27, 14 users,  load average: 24.58, 16.56, 11.91
- n20-3: 04:12:19 up 22 days,  4:28, 14 users,  load average: 14.94, 14.95, 11.63
- n20-floor: 04:13:20 up 22 days,  4:29, 14 users,  load average: 9.08, 13.47, 11.34
- n200-1: 04:08:57 up 22 days,  4:25, 14 users,  load average: 14.10, 10.49, 9.49
- n200-2: 04:14:20 up 22 days,  4:30, 14 users,  load average: 5.73, 11.61, 10.83
- n200-3: 04:15:23 up 22 days,  4:31, 14 users,  load average: 9.44, 11.45, 10.81
- n200-floor: 04:16:24 up 22 days,  4:32, 14 users,  load average: 4.75, 9.72, 10.26
- n200-seed1: 04:17:24 up 22 days,  4:33, 14 users,  load average: 5.91, 9.19, 10.04
- n200-seed2: 04:18:26 up 22 days,  4:34, 14 users,  load average: 3.83, 7.96, 9.56

The R1 zero-peer-line and zero-card-subscription gates remain **EXPECTED-FAIL** until the wanted-set slice lands. These are local observations under varying load, not a WAN measurement or performance budget.
