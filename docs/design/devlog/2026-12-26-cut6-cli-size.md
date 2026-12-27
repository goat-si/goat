# Cut #6: goat2 over its size ceiling again

Nightly release run 51864408329 (`926720eed402`) failed on macOS arm64, Linux x64 and Linux arm64 because `goat2` was 41 to
61 MB over its ceiling in `scripts/release/host-size-budget.json`. No ceiling is raised here.

Work class: C4 (release).

## Baseline & Audit Evidence

Bytes on linux-x64, Rust 1.95, `cargo build --release --locked -p goat2-host --bin goat2 --features
goat2-host/semantic-onnx-dynamic` with `CARGO_PROFILE_RELEASE_LTO=false` as in a nightly. Each row adds to the one above.

| Build | goat2 | Against the ceiling of 61,996,936 |
|---|---:|---:|
| `926720eed402` | 123,085,568 | 198.5% |
| `goat2 schema` without the generator | 71,264,768 | 114.9% |
| `goat2 pr` without the client frame decoder | 64,372,672 | 103.8% |
| `bin/goat2.rs` without the `goat2_host` library | 49,785,912 | 80.3% |
| schemas deflated, where the rows above used zstd (`7e41b8dde856`) | 49,632,160 | 80.1% |

The release run measured 122,750,968 for the first row. It links with Zig, these builds with the Rust toolchain's LLD.

On macOS arm64, `7e41b8dde856` is 32,209,680 bytes, 91.5% of its ceiling of 35,187,124 (75,932,944 in the failed run).

Causes, found with linker maps of this commit and of `1636d966ec`, the last nightly that passed:

- `goat2 schema` (#7373) ran `goat2_contracts::codegen`, which holds the schemars and ts-rs code of all 488 root types.
- `goat2 pr` (#7373) made its two frames as JSON and read them with `serde_json::from_value::<ClientFrame>`. That links the
  host's decoder of every client frame. The passing nightly had none of it.
- `bin/goat2.rs` called the `goat2_host` library only to stamp the version. LLD drops the unused code of the host crates behind
  it and keeps their exception tables. They were 25.0 MB in the passing nightly already and grow with every host feature.

## Decisions

- `goat2 schema` prints the committed files of `packages/contracts-rs`, packed by `crates/goat2-host-cli/build.rs`. A test compares
  the pack with the generator, which is linked into that test only.
- Deflate, not zstd. zstd packs smaller (564 against 799 KB) but was not linked into `goat2`, and its decoder is 364 KB. It
  would also be a C library compiled for the build machine. The definitions the schemas share are stored once.
- `goat2 pr` builds the frames field by field with the checks of the contracts crate. `PullRequestRef::is_valid` is the check the
  decoder used, now public. A test puts valid and invalid commands through both ways and expects the same answer.
- `run_main` takes the version, so a `goat2` without a stamp does not compile.

## Review

One independent review of `7e41b8dde856` (Opus 5.6, high): 0 P0, 0 P1, 1 P2, 3 P3. All four are fixed: the version test could not
see a missing stamp, the build script read files that Git ignores, CI did not select `goat2-host-cli` for a change in
`packages/contracts-rs`, and two doc statements were wrong.

## Verification Proofs

On Linux x64, on `7e41b8dde856`, before the review fixes:

- `cargo clippy --locked -p goat2-host-cli -p goat2-host -p goat2-contracts --all-targets -- -D warnings`: passed.
- `cargo test --locked -p goat2-host-cli`: 227 passed. `cargo test --locked -p goat2-contracts`: 1,091 passed.
- 28 calls of `goat2 schema`, `--version`, `--help` and `pr` with bad arguments: same output, error text and exit code as the
  program of `926720eed402`, byte for byte.
- `node scripts/check-ratchets.ts` and `python3 scripts/check-layers.py --manifests`: passed.

After the review fixes: `cargo fmt --all -- --check`, `node scripts/check-discipline.ts` and
`scripts/ci-select-rust-crates.test.py` (42 tests) passed. The pull request lists the builds and tests repeated on its head.

The macOS size was built with `CARGO_PROFILE_RELEASE_BUILD_OVERRIDE_STRIP=none`, because that Mac could not load stripped macros.

NOT RUN: linux-arm64 and Windows builds, a build with Zig, `goat2 pr` against a live host, and the full workspace suite.

## Open Gaps

- `goat2` still has 13.4 MB of exception tables on Linux, most of them of code it does not use.
- The ceilings can be lowered with `--tighten` after a nightly with these sizes.
