# Cut #5: goat2 over its size ceiling

Nightly release run 51714609815 (`5b9b2d7b50dd`) failed on macOS arm64, Linux x64 and Linux arm64 because `goat2` was larger than
its ceiling in `scripts/release/host-size-budget.json`. No ceiling is raised here.

Work class: C4 (release).

## What failed

Bytes. The previous nightly is `goat2-v0.1.0-nightly.20261224.4` (`4db6d952f7b0`), read from its server archives. The failed
sizes are from the job logs.

| Target | Binary | Previous nightly | Failed run | Ceiling | Failed run against ceiling |
|---|---|---:|---:|---:|---:|
| macos-arm64 | goat2 | 34,164,912 | 36,971,808 | 35,187,124 | +1,784,684 |
| macos-arm64 | goat2-host | 396,583,952 | 407,367,520 | 408,403,521 | -1,036,001 |
| linux-x64 | goat2 | 59,676,608 | 63,159,616 | 61,996,936 | +1,162,680 |
| linux-x64 | goat2-host | 482,407,768 | 490,892,432 | 497,040,121 | -6,147,689 |
| linux-arm64 | goat2 | 57,105,304 | 60,877,800 | 59,287,954 | +1,589,846 |
| linux-arm64 | goat2-host | 427,203,088 | 433,615,920 | 439,548,578 | -5,932,658 |

The macOS leg builds with thin LTO: only `host_xbuild` and `desktop_other` set `CARGO_PROFILE_RELEASE_LTO=false`, so the macOS
ceilings belong to thin LTO and the Linux ones to `LTO=false`.

## Cause

- `goat2` grew 5.8 to 8.2% between the two nightlies, and the ceilings leave about 3%. In that range `goat2-host-cli` gained
  about 3,100 lines with tests, mostly `goat2 doctor` and thread cleanup. The growth was not split by commit.
- Much of the size is repeated code. In a linker map of `goat2` (`LTO=false`, macOS), 11.5 of 28.5 MB of machine code came from
  the `goat2-host` crate, mostly serde and drop code for the contracts, and only 1.7 MB from `goat2-host-cli`. Several codegen
  units kept their own copy: `drop_in_place::<ClientFrame>` was there four times at 49 KB each.

## Measurements

macOS arm64, Rust 1.95, the package set of the release leg. Rows on one commit and one LTO mode compare directly.

| Commit | LTO | Profile | goat2-host | goat2 |
|---|---|---|---:|---:|
| `021affd6af` | false | before | 450,314,640 | 40,898,976 |
| `021affd6af` | false | `s` on the CLI (`goat2` relinked alone) | not built | 40,581,312 |
| `021affd6af` | false | `s` on the dispatch (`goat2` relinked alone) | not built | 41,123,408 |
| `021affd6af` | false | `s` on the CLI and the dispatch | 438,435,792 | 52,213,424 |
| `021affd6af` | false | one unit: host | 445,932,208 | 36,695,856 |
| `021affd6af` | false | one unit: host and CLI, `s` on the CLI | 446,172,656 | 35,812,640 |
| `021affd6af` | false | one unit: all three, `s` on the CLI and the dispatch | 428,063,376 | 46,556,528 |
| `021affd6af` | false | one unit: host and dispatch, `s` on the dispatch | 427,934,384 | 37,199,392 |
| `021affd6af` | false | **chosen**: one unit for all three, `s` on the dispatch | 427,934,240 | 36,684,656 |
| `021affd6af` | thin | before | 411,441,984 | 36,996,064 |
| `021affd6af` | thin | one unit: host and CLI, `s` on the CLI | 407,789,904 | 32,993,632 |
| `14b6531ca4` | thin | **chosen** | 392,845,840 | 33,558,400 |

"Host" is `goat2-host`, "CLI" is `goat2-host-cli`, "dispatch" is `goat2-host-mcp-dispatch`. `goat2-host` has `s` in every row.
`14b6531ca4` is two commits after `021affd6af`.

## Decisions

- One codegen unit for the three crates, and `opt-level = "s"` for the dispatch. With thin LTO, `goat2` is at 95.4% and
  `goat2-host` at 96.2% of the macOS ceilings. Before, at `021affd6af`, both were over: 105.1% and 100.7%.
- `goat2-host-cli` keeps opt-level 3. `s` there alone saves 0.8%. Together with `s` on the dispatch it adds about 9 to 11 MB to
  `goat2`. In the linker map of that build the CLI held 12.4 MB and the dispatch 8.2 MB, mostly the same kinds of serde code.
  rustc shares generic code out of crates built for size, and neither crate depends on the other, so two copies are the
  likely reason.
- The profile with the smallest `goat2` (one unit for host and CLI) was not chosen, because `goat2-host` stayed at 99.8% of its
  macOS ceiling.
- The dispatch was read for heavy work: file search and repo mapping run in other crates. What stays is requests, JSON and
  size-capped patches. It was not benchmarked.

## Review and open points

- One independent review of `dba1dbe3e3`: no P0, no P1. Its points on this entry and on the wording in `Cargo.toml` and
  `docs/RELEASE.md` are taken in.
- Open: one codegen unit can make the dispatch slower to compile. Windows x64 is the leg with the least time left (two recent
  runs took 168 and 169 of 210 minutes). Watch it in the next nightly.
- NOT RUN: a benchmark of tool calls, a Windows build, and a compile time comparison of the dispatch.
