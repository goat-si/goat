# Fat LTO for the macOS arm64 host

## Goal

A smaller `goat2-host` for macOS arm64 with fat LTO and the unwind flags, with panic recovery kept. Target: the first Nightly after
v0.1.0. The change is in `scripts/release/build-mac-host.sh` and `scripts/build-dev-app.sh`.

Work class: C4 (release).

## Baseline

Observed on 2026-12-27 on macOS 27.0 arm64 (15 cores, 48 GB), Rust 1.95, at `b647ab1ddfa6c9874a49f7ed94cda13d7e3e19c9`, with the
release leg's cargo arguments, deployment target 13.0, path remapping, line tables and packed debug info. All builds also set
`profile.release.build-override.strip = "none"`, because stripped proc macros do not load on macOS 27 (devlog
2026-12-27-host-size-opt-level-s). One build at a time.

## The form

Cargo has no LTO setting per package. `cargo rustc` passes a flag to the last compile only, and the dependencies carry LLVM bitcode
in both LTO modes. So the leg takes two steps, both with `--config profile.release.codegen-units=1` and with
`-Cforce-unwind-tables=no -Cllvm-args=--emit-compact-unwind-non-canonical` in `RUSTFLAGS`:

```sh
cargo build --release --locked -p goat2-host -p goat2-acp-mcp-bridge -p goat2-screen-cell -p goat2-sandbox \
  --bin goat2 --bin goat2-acp-mcp-bridge --bin goat2-screen-cell --bin goat2-sandbox-exec
cargo rustc --release --locked -p goat2-host --bin goat2-host -- -C lto=fat
```

The first step keeps thin LTO. The second reuses its dependencies and compiles only `goat2-host`. Since #7581 the first step also builds
`aside-acp`. A test compares both steps with the list of shipped binaries.

## Sizes

| Bytes | Thin, as shipped | Two steps, default codegen units | Two steps, one codegen unit |
|---|---:|---:|---:|
| goat2-host | 303,667,008 | 205,475,040 | **184,173,824** (-39.4%) |
| goat2-host as tar.gz | 113,781,542 | 92,731,180 | 83,230,336 |
| __text | 205,154,272 | 166,698,744 | 147,880,284 |
| __eh_frame | 33,644,680 | 54,676 | 54,804 |
| __gcc_except_tab | 14,912,564 | 11,457,660 | 9,528,304 |
| __unwind_info | 5,453,144 | 1,871,616 | 1,752,944 |
| Functions | 583,070 | 254,250 | 234,648 |
| goat2 | 36,495,456 | 32,367,456 | 29,912,272 |
| goat2-acp-mcp-bridge | 5,606,816 | 4,979,360 | 4,227,936 |
| goat2-screen-cell | 2,187,264 | 2,104,704 | 2,054,320 |
| goat2-sandbox-exec | 1,317,456 | 1,201,872 | 1,149,568 |

One cargo call with fat LTO for `goat2-host` alone gave 183,381,440 bytes on the older base `2b747c0bf534`, so the `cargo rustc` form
is fat across all crates.

## Time and memory

| | Thin | Two steps, default codegen units | Two steps, one codegen unit |
|---|---:|---:|---:|
| Whole leg | 650 s | 453 + 1,314 s | 453 + 924 s |
| Largest process | 14.6 GB | 32.8 GB | 31.9 GB |
| Highest total of the build tree | 23.3 GB | 23.3 GB, then 31.2 GB | 27.4 GB, then 30.5 GB |

- The times do not compare exactly. kache served 30 crates of the thin leg and 257 of the other. A second fat host step took 1,202 s.
- Swap grew by 0 to 1.9 GB over four fat host steps, at most 1.9 GB within 30 s. The lowest free share was 35%.
- Owner decision: the kernel's memory pressure level gates the host step, and available memory is only logged. The level during these
  builds was not recorded.

## The release script

`scripts/build-dev-app.sh` runs the two steps for Nightly and Stable. Dev keeps one step with thin LTO. The second step is
`scripts/release/build-mac-host.sh`, which reads `kern.memorystatus_vm_pressure_level`:

- Before the first step, and again before the host step: level 1 starts at once, any other level waits. Both steps share 10 minutes. When
  they run out before the first step, Nightly starts it with a warning and the host step decides again.
- During: it stops the build when level 4 lasts 60 s or swap grows by more than 4 GB within 60 s. That is about twice the fastest
  growth seen in a build that finished well.
- After a refusal or a stop, Nightly builds the host with thin LTO and warns. Stable fails. A compile error fails both.
- The log and the job summary name the form that was built, its size and the reason for a fallback.

`FAT_LTO_HOST=off` in `scripts/build-dev-app.sh` brings back the one thin command, with a warning in the log. `GOAT2_FAT_LTO_HOST` does the same for one
Nightly. Stable refuses the variable, because it has to use the form its commit names. An independent review found that the variable could
make a thin Stable without a word. Only Nightly and Stable on Apple silicon use the fat step.

The build section of `scripts/build-dev-app.sh` ran for Nightly on the same Mac at `63362751b06e`, with the unwind flags. The whole script was
not run, because it refuses to make a Nightly without a Developer ID signature:

| | Result |
|---|---:|
| goat2-host | 184,173,824 bytes, 83,231,492 as tar.gz |
| First step, then host step | 485 s, then 944 s |
| Highest total of the build tree | 30.7 GB in the first step, 30.0 GB in the host step |
| Pressure level, swap growth, lowest free share | 1 throughout, 0 MB, 50% |

The size check of the release job passed on the result. The host answered `/health` and stopped with exit 0, and its dSYM has the same
UUID. A signal sent in the instant `/health` first answers can come before the signal handler and ends the process directly.

The section ran once more at `6c54c2c145ef`, on top of the dSYM line number fix (`44f4d86fbf7`), with `GOAT2_KEEP_HOST_DSYM=1`. Another lane
was building on the same Mac and this build ran at the lowest priority for much of the time, so its times are not used:

| | Result |
|---|---:|
| goat2-host | 184,173,824 bytes, 83,231,471 as tar.gz |
| __eh_frame | 54,804 bytes, ceiling 1,000,000 |
| Symbols, unpacked and as zip | 737,124,371 and 180,407,520 bytes |
| `dsymutil`, largest sample | 6.2 GB |
| `dsymutil`, time | about 32 s, from samples every 2 to 3 s |
| Pressure level | 2 for short moments, else 1. No swap growth in the host step |

- The separate host step passes the link argument of the fix, and `check-host-dsym.sh` passes (`main.rs:23`).
- `atos -i` on 1,000 random code addresses: 877 give file and line in every frame, and 645 have inlined frames, up to 30 deep. For 104 of
  them the innermost line is 0, which means the compiler assigned none. The other 123 have no line. Most are functions of the prebuilt
  ONNX runtime.
- `dsymutil` took 518 s on a thin host on another Mac. The likely reason for the difference is that the fat host comes from one object file
  and the thin host from hundreds. That was not checked.

## Memory of the first step

Thin LTO, one codegen unit, no compiler cache, one run each:

| Cargo jobs | Time | Highest total | Largest process |
|---|---:|---:|---:|
| 15 | 830 s | 26.2 GB | 10.9 GB (goat2) |
| 6 | 576 s | 27.2 GB | 14.8 GB (goat2-contracts) |
| 4 | 679 s | 24.4 GB | 17.6 GB (goat2-contracts) |

The peak is the sum of several compilers. Fewer jobs do not bring it near 15 GB, because `goat2-contracts` alone takes more. So the gate
also runs before this step, and the job count stays as it is. The step is not watched while it runs.

## The size ceilings

`host-size-budget.json` has two ceilings for this host. `goat2-host-fat` is 200,000,000 bytes, 8.6% above the measured size, because the
release Mac has not built it yet. A nightly can lower it. `goat2-host` stays at 800 MiB and holds for a thin build. The build script writes
the form and the size to `target/release/goat2-host.form`, and the check picks the ceiling from it. A fat host over its ceiling fails a
Nightly, and an announced fallback does not. A form file that does not match the binary fails the check.

## Behaviour

Fat against thin, with a temporary panic hook that was never committed:

- Panics in a task, a blocking task, a thread, a request handler and under `catch_unwind` below a function that cannot unwind were
  contained. All destructors ran, `/health` answered 200 after each, and the host stopped with exit 0.
- Five broken ONNX models gave the same errors in both builds, and the embedding worker kept answering.
- Start, `/health` and stop passed, also for an ad-hoc signed copy that passed `codesign --verify --strict`.
- `RUST_BACKTRACE=full` is shorter, because fat LTO inlines more: task 38 to 25 frames, blocking 28 to 21, thread 21 to 19, caught 65 to
  41, handler 63 to 39. The missing frames are from tokio, hyper, futures and the standard library. The probe functions were marked
  never-inline, so functions of this repository can disappear in the same way.
- The dSYM matches the binary's UUID and `atos` names functions. It had no line numbers in this build. The dSYM of nightly 20261226.4 has none either,
  so this is an older problem. It matters more here, because line information is what restores inlined frames.

## Speed

The real `goat2-host` in three builds of the same source: opt-level 3 by default as before #7532, thin as shipped, and fat. 12 rounds,
rotating order, fresh data folder with 1,000 threads each time. The map covers 8,879 files. Medians:

| Measure | Before #7532 | Thin | Fat |
|---|---:|---:|---:|
| Start until `/health` answers | 265 ms | 261 ms | 261 ms |
| Cold repository map | 2,829 ms | 2,899 ms | 2,629 ms |
| Cold repository map, CPU time | 16.5 s | 17.1 s | 15.2 s |
| Warm repository map | 645 ms | 648 ms | 636 ms |
| CPU time while the search index fills | 2.88 s | 2.91 s | 2.84 s |
| One search | 2.82 ms | 2.76 ms | 2.74 ms |
| Start that rebuilds the card index | 279 ms | 280 ms | 274 ms |

Paired by round, with a 95% bootstrap range of the median:

- Cold map, fat against thin: -8.2% (-11.2 to -6.2), faster in 11 of 12 rounds.
- Cold map, thin against before #7532: +0.4% (-2.1 to +3.8). The 7% that a small benchmark program suggested for #7532 does not show
  on the host.
- Start, search and the card index rebuild show no difference between fat and thin.

## The thin fallback

Measured on the same Mac without the unwind flags, by giving the script a false pressure level of 2. The real compiler ran. Only the
`goat2-host` package was compiled, which is what a fallback does in a release.

| Cargo jobs | Time | Largest process |
|---|---:|---:|
| 15 | 149 s | 25.5 GB |
| 4, chosen | 255 s | 14.6 GB |
| 2 | 469 s | 13.2 GB |

- The host has 243,022,864 bytes each time, 45.9 MB more than the fat one built the same way.
- With the unwind flags and four jobs it took 254 s and 14.5 GB. The host then has 217,908,096 bytes, 33.7 MB more than the fat one, and
  the size check accepts it as the fallback.
- With 15 jobs the fallback would need almost as much memory as the fat step. Four jobs need as much as the thin build shipped today.

## Time against the job limit

Corrected on 2026-12-29: the times below were too high. The first Nightly took 42.8 minutes and not up to 86. See "First Nightly".
The table stays as the record of what the limits were based on.

The macOS job may take 200 minutes with this change, and 120 before it (#7548). The last six successful nightlies took 29 to 45
minutes. In three of them the release Mac needed 23 to 26 minutes for the cargo step and 5.1 to 5.5 for the Pen node. This Mac took 11 and 2.4. Cache states are not known
to be equal. The table multiplies this Mac's slowest times by 2.3, which is a cautious estimate and no measurement:

| Case | `dsymutil` as measured on a fat host | `dsymutil` as on a thin host, 21 minutes |
|---|---:|---:|
| Today, slowest of those nightlies | 45 | |
| Fat LTO, no wait | up to about 86 | up to about 106 |
| Fat LTO after the full wait of 10 minutes | up to about 96 | up to about 116 |
| Full wait, fat step stopped at its end, thin fallback | does not apply | up to about 131 |

- The fallback builds a thin host, so it needs the long `dsymutil`. It starts only when 46 of the 200 minutes are left: 10 for the thin
  build, 21 for `dsymutil` (518 s times 2.4) and 15 for the rest of the job, which took 12 to 14 minutes. After minute 154 the build
  fails and says so.
- With 120 minutes the last case of the table does not fit. The owner set the limit to 200 on 2026-12-27. That leaves room for a slow Mac.
  The wait for memory and the 46 minutes stay the same.
- The job start is the creation time of `_github_workflow` in the runner's temp folder. The runner empties that folder for each job, and the
  first step creates this one. The event file inside is written again in every step, so its own time is wrong for this.
- The fat step has no time limit of its own. If the release Mac is slower than estimated, the job limit ends it.
- The Windows builds take longer, 178 minutes in nightly 20261226.4 as reported by the coordinator, so this job does not decide how long a
  release takes. The first Nightly shows the real times.

## Stable when memory stays short

Stable stops with a message after 10 minutes of waiting. This stays unless the owner says otherwise. He was told on 2026-12-27 and has
not objected. The other choices:

- Wait up to 30 minutes, then stop. With the estimate above that comes to about 116 minutes.
- Fall back to thin like Nightly. `goat2-host` is then about 34 MB larger, and users get a form that no Nightly tested.

In every case, look at the summary of the Nightly that Stable is cut from. If that one fell back to thin, a fat Stable is the
untested form.

## Independent review

Two read-only rounds on 2026-12-27, each with one blocking finding. Both are fixed, with tests that fail without the fix:

- A variable could make a thin Stable without a word (`7ccc57fbf76a`). Stable now refuses it.
- A job cancelled while the script was ending the fat build for memory went on to the thin build and exited 0 (`0bc2b8c5bbc1`). A signal
  now ends the script as a failed build, together with the compiler. The older script did not handle a second signal either.

The coordinator read the second fix afterwards and asked for no change. NOT RUN: a real cancelled GitHub job.

## First Nightly

Observed on 2026-12-28 in release run 52312937399, `goat2-v0.1.1-nightly.20261228.2` at `14b7f8f9d9a6`, on the release Mac (64 GB). Compared
with `goat2-v0.1.1-nightly.20261228.1` at `5d306c832f82`, the last one with thin LTO:

| | 20261228.1, thin | 20261228.2, fat |
|---|---:|---:|
| goat2-host, bytes | 303,801,728 | 186,307,968 |
| goat2, bytes | 36,473,216 | 30,178,048 |
| Host archive `goat2-host-darwin-arm64.tar.gz`, bytes | 153,792,246 | 121,820,955 |
| Step "Build signed macOS application", seconds | 833 | 1,804 |
| Whole job, minutes | 24.7 | 42.8 of 200 |

- The first cargo step took 524 s and the host step 1,129 s. The form was fat, with no wait and no fallback.
- Memory pressure: level 1 before both steps, 2 at most, swap grew by 0 MB, lowest free share 32%. No limit triggered.
- `check-host-dsym.sh` passed, `__eh_frame` has 54,804 bytes, and the symbol archive has 181.9 MB. The host is at 93.2% of its ceiling.
- The app was signed with the Developer ID and notarized, and the release check passed all 275 points.

What the estimates got wrong:

- Time. The release Mac was assumed to take 2.3 times as long as the measuring Mac. Against the slowest run here (500 s and 970 s) it took
  1.05 times as long for the first step and 1.16 times for the host step. The factor came from older nightlies whose cargo step took 23 to
  26 minutes. In 20261228.1 that step took 11.3, so the state of the compiler cache or other work on that Mac is the likely reason. A
  nightly with a cold cache can still be slower than this one.
- The 46 minutes kept free for the fallback rest on the same factor (2.4) and are probably too cautious. They stay as they are.
- Level 2 for a moment was no surprise. The build at `6c54c2c145ef` above had touched it too.

## Open

- The build of the final commit, on `goat2` with #7585 and #7587, is in the text of the pull request.
- NOT RUN: a Stable build with fat LTO. The build on the release Mac, signing and notarization ran in the first Nightly.
- `sample` and the debugger check of the ONNX exception passed on the fat host of `b647ab1ddfa`, as reported by another lane on another Mac.
- NOT RUN: a real stop or fallback under memory pressure. The tests cover both with fake tools. The first Nightly did not need the
  job start time, so it was not read in a real GitHub job yet.
- NOT RUN: `build-mac-host.test.ts` on Linux, where CI runs it.
