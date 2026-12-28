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
- Inferred: 14 runner jobs at that rate use about 25 GiB, and both first steps 44 GiB. The slice of the runners allows 96 GiB
  before it slows them down. So no leg waits for the other.
- Inferred: the host build step of a Nightly grows from 13 to 14 minutes to about 31 on x64 and from 20 to 23 to about 40 on arm64.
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
- Panics and thread stacks: PENDING.

## Decision

`scripts/release/build-linux-host.sh` builds both steps for Nightly and Stable. It needs 48 GiB available, counting the limits of the
runners' slice, and waits up to 10 minutes. Then Nightly builds as before and says so, and Stable fails, as on macOS. `FAT_LTO_HOST`
in the script is the off switch.

## Known gap, for every form

The shipped Linux host is stripped, so its crash output has no function names. A separate symbol file with line tables would fix that and
would also name inlined functions. It is a possible later change.

## NOT RUN

- NOT RUN: Stable form on arm64, both first steps at the same time, a release job with this change.
- NOT RUN: arm64 hardware that runs Linux directly, other distributions, glibc older than 2.39 at run time.
- NOT RUN: the speed of the thin Stable form, and speed on an idle x64 machine.
