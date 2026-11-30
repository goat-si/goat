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
