# Fat LTO for the Linux host

## Goal

A smaller `goat2-host` for linux-x64 and linux-arm64 with fat LTO, with panic recovery and complete crash traces kept, and
without crowding out the CI jobs that share the release runner. Follows `2026-12-27-host-fat-lto-macos`.

Work class: C4 (release).

## Baseline

Observed on 2026-12-28 at `98d61eb635a065aad65a4ccbb8f5a2943befa9e4`, Rust 1.95, Zig 0.17.1, cargo-zigbuild 0.24.1, glibc floor 2.28,
on the x64 machine of the release runners (32 threads, 121 GiB). Every build was cold, had 8 cores at the lowest priority and a
memory limit of 44 GiB. arm64 was cross-built there. Do not compare these times with a release job, which has more cores.

## The form

```sh
cargo zigbuild --release --locked --target <triple>.2.28 --config profile.release.codegen-units=1 <every binary except goat2-host>
cargo-zigbuild rustc <the same arguments> -p goat2-host --bin goat2-host -- -C lto=fat
```

Both steps run with `CARGO_PROFILE_RELEASE_LTO=thin`. Only `goat2-host` is compiled in the second one. arm64 adds
`-C llvm-args=-enable-machine-outliner=never` to it.

## Sizes

| Bytes | x64 Nightly (LTO off) | x64 Stable (thin) | x64 fat | arm64 Nightly (LTO off) | arm64 fat, no outliner |
|---|---:|---:|---:|---:|---:|
| goat2-host | 321,259,624 | 303,489,224 | **203,218,120** | 295,902,232 | **177,726,872** |
| as tar.gz | 118,675,902 | 108,205,269 | 85,333,817 | 110,027,083 | 79,677,459 |
| .text | 211,518,502 | 210,493,878 | 154,398,518 | 194,844,164 | 129,806,724 |
| .eh_frame | 31,764,676 | 29,209,260 | 11,486,144 | 33,345,132 | 11,397,916 |
| .gcc_except_table | 27,650,284 | 15,081,588 | 8,933,880 | 29,370,500 | 9,700,704 |
| goat2 | 53,399,736 | 38,379,056 | 35,244,912 | 51,133,648 | 30,894,336 |
| aside-acp | 11,294,200 | 7,151,496 | 6,083,232 | 10,853,768 | 5,437,544 |
| goat2-acp-mcp-bridge | 6,502,728 | 6,132,520 | 5,155,008 | 5,953,960 | 4,609,008 |
| goat2-screen-cell | 2,300,208 | 2,221,192 | 2,174,112 | 2,160,736 | 2,022,216 |
| goat2-sandbox-exec | 1,682,336 | 1,607,880 | 1,543,816 | 1,499,720 | 1,344,600 |

## Time and memory

| 8 cores | x64 Nightly | x64 Stable | x64 fat | arm64 Nightly | arm64 fat, no outliner |
|---|---:|---:|---:|---:|---:|
| Seconds | 955 | 1,118 | 674 + 1,253 | 848 | 778 + 1,199 |
| Peak of the build, GiB | 14.0 | 13.3 | 22.4, then 18.8 | 11.6 | 21.6, then 18.4 |

- Both second steps at the same time: 18.7 and 18.5 GiB, 35.4 GiB together, 1,249 and 1,304 s without a pause of 370 s for CI.
  The sizes were those of the single builds. At least 61 GiB stayed available, and up to 12 runner jobs used at most 21.3 GiB.
- Inferred: 14 runner jobs at that rate use about 25 GiB. Both first steps add 45 GiB (measured below). The slice of the runners allows 96 GiB
  before it slows them down. So no leg waits for the other.
- Inferred, corrected under "First Nightly": the host build step of a Nightly grows from 13 to 14 minutes to about 31 on x64 and from 20 to 23 to about 40 on arm64.
  The measured release times were scaled by the ratio of the first step here, plus the second step, which runs mostly on one core.

## The arm64 peak and the machine outliner

The second step needed 41.1 GiB on arm64 and 18.8 on x64. It climbed by about 4 GiB per minute during the last six minutes. LLVM
runs its machine outliner by default on arm64, and that pass keeps the machine code of the whole program in memory. With
`-enable-machine-outliner=never` the peak was 18.4 GiB, the time 1,199 s instead of 1,167, and the file 9,280 bytes larger. The
running compiler had the flag and `lto=fat` in its arguments.

It is an LLVM option without a stability promise. When `rust-toolchain.toml` changes, check that the build accepts it and measure the
peak again. macOS arm64 may profit as well. That is a separate change and was not tried.

## Behavior on x64

- Start, `/health`, and exit code 0 on SIGTERM and SIGINT with every form.
- ONNX: five broken models return the same errors, the worker keeps running, and the product's embedding model gives the same vectors.
- Speed, 9 interleaved rounds beside CI jobs, median [range], Nightly form -> fat: cold repository map 2,968 [2,864..3,370] ->
  2,942 ms [2,766..3,040], warm map 641 [555..710] -> 625 ms [521..670], search 5.11 [4.50..5.82] -> 4.28 ms [4.09..4.55],
  start 234 [195..245] -> 223 ms [194..252]. Only the search difference is larger than the spread.
- Panics in a task, a blocking task, a thread, a caught nested call and a request handler, with a temporary test hook and unstripped
  hosts: the host keeps serving, destructors run, every trace reaches the first function of its thread, and no frame is unknown. Our
  functions in the traces are the same (7, 6, 6, 8, 6). Traces are shorter, at most 74 -> 51 frames, because library calls are inlined.
- The functions of that hook are never inlined, so the stacks of the 46 threads of both idle hosts were compared too. All are complete,
  878 -> 531 frames. Five of our functions are inlined into their thread's first function and lose their name:
  `stall::write_lines`, `card_forward::Relay::run`, `SearchIndex::run_documents`, `Documents::wait_for_work` and
  `compact_queue::run_worker`.

## Behavior on arm64

Reported by another lane on 2026-12-28, Ubuntu 24.04 arm64 virtual machine, glibc 2.39, 4 cores, 8 GB, for the form above:

- Start, `/health`, clean stop and the ONNX errors: the same as the Nightly form. Embedding vectors match.
- Embedding 32 texts took 109.1 to 112.6 ms instead of 108.2 to 108.4, so fat was about 1 to 4% slower in each of three rounds.
- Start, search, cold and warm map in two sets of 7 rounds: all ranges overlap. No regression found, and too noisy to claim a gain.
- Panics, with the same hook and unstripped hosts of both forms: the host keeps serving after each one and exits with 0. Frames, Nightly
  form -> fat: task 46 -> 35, blocking task 36 -> 31, thread 29 -> 29, caught 75 -> 51, handler 73 -> 49. Our functions are the same
  (7, 6, 6, 8, 6), and every trace ends in the thread's first function.
- The 18 thread stacks of both idle hosts are complete, 255 -> 189 frames, with 6 -> 1 of our functions named.
- Without the machine's `libc6-dbg` package, every trace of both hosts ended in 2 unknown frames, both inside the stripped libc. With
  it they have names. Installing it also moved `libc6` from 2.39-0ubuntu8.9 to 2.39-0ubuntu8.14.
- The script that counted the stacks printed "1 complete of 18" for both hosts. Its list lacked `thread_start`, the name of a thread's
  first function on arm64. The raw debugger output shows 17 threads that end there and the main thread in `main`.

## Decision

`scripts/release/build-linux-host.sh` builds both steps for Nightly and Stable. It needs 48 GiB available, counting the limits of the
runners' slice, and waits up to 10 minutes. Then Nightly builds as before and says so, and Stable fails, as on macOS. `FAT_LTO_HOST`
in the script is the off switch.

## Real run of the script

Observed on 2026-12-28 at `ad62bdf2774c`, both targets started together in fresh checkouts, Nightly settings, 8 cores each, never paused:

| | linux-x64 | linux-arm64 |
|---|---:|---:|
| goat2-host | 204,282,376 | 178,639,688 |
| as tar.gz | 85,820,690 | 80,153,374 |
| First step + second step, seconds | 869 + 1,112 | 872 + 1,171 |
| Peak of each step, GiB | 22.6, 19.1 | 22.3, 18.1 |

- Both together peaked at 44.9 GiB in the first step and 35.7 in the second. At least 66 GiB stayed available.
- The size check read the recorded form and passed, all six binaries were there, none needs a glibc newer than 2.28, and none holds a
  path of the build folder. The x64 host answered `/health`, stopped cleanly and passed the ONNX checks.
- The wrapper's own 44 GiB limit was hidden from the memory check, which rightly refused to start with it (43 GiB available). Read
  through the same function, the slice of the runners had 92 GiB left.
- A commit that only changed this entry followed.

## First Nightly

Observed on 2026-12-28 in release run 52312937399, `goat2-v0.1.1-nightly.20261228.2` at `14b7f8f9d9a6`, compared with
`goat2-v0.1.1-nightly.20261228.1` at `5d306c832f82`, the last one without fat LTO:

| | linux-x64 | linux-arm64 |
|---|---:|---:|
| goat2-host, bytes | 320,262,680 -> 204,455,016 | 294,992,120 -> 178,788,088 |
| goat2, bytes | 53,246,696 -> 35,415,664 | 51,050,384 -> 31,060,896 |
| Host archive (`goat2-host-linux-*.tar.gz`), bytes | 207,641,483 -> 164,758,370 | 189,457,444 -> 150,189,949 |
| First step + second step, seconds | 666 + 1,076 | 647 + 1,148 |
| Step "Build Rust host binaries", seconds | 849 -> 1,742 | 1,370 -> 2,248 |
| Whole job, minutes of 120 | 31.0 -> 42.0 | 23.8 -> 38.5 |

- Both hosts were fat, with no wait and no fallback. They built side by side. x64 started with 80 GiB available and arm64 with 93.
- The hosts are at 92.9% and 91.7% of their ceilings.
- Windows x64 was the longest job of the release with 72.4 minutes. The release was published 1 h 40 min after its start, and
  20261228.1 took 1 h 42 min.

What the estimates got wrong:

- Time was slightly too high: about 31 minutes for the x64 step, which took 29.0, and about 40 for arm64, which took 37.5.
- The arm64 step also builds the Pen node (502 s in 20261228.1, 452 s now). The estimate scaled that part as if it were host build.
- The two host build steps together took about 30 runner minutes more. The estimate given to the coordinator was 35.

The peak memory of the release builds is not in their logs, so it is not confirmed there.

## Known gap, for every form

The shipped Linux host is stripped, so its crash output has no function names. A separate symbol file with line tables would fix that and
would also name inlined functions. It is a possible later change.

## NOT RUN

- NOT RUN: Stable form on arm64, a Stable release with this change, a real fallback for lack of memory.
- NOT RUN: panics on the stripped hosts as shipped, and any start of the arm64 host of the real run.
- NOT RUN: arm64 hardware that runs Linux directly, other distributions, glibc older than 2.39 at run time.
- NOT RUN: the speed of the thin Stable form, and speed on an idle x64 machine.
