# P4-F: release profile and child model/options inheritance

## Goal
Shipped Rust binaries build with thin LTO and stripped symbols, and a child agent (`thread.start`,
`task.create` local or remote, `thread.launch`) keeps its parent's model and provider options
(`reasoningEffort` included) unless the call names others, without carrying one provider's options to
another.

## Baseline & Audit Evidence
Baseline `origin/goat2` 2d63fffcb11 (2026-12-09). Read from code at that commit:
- `crates/goat2-host-core/src/core/mcp_ops/child_start.rs` (child_selection): exact inheritance
  without a target, and same-model option merging, already worked. A model switch on the same instance
  dropped every parent option, so the child fell back to the provider's default effort.
- `crates/goat2-host-core/src/mcp/remote_dispatch/task_create.rs`: a remote task naming only a model
  or only options sent the requested options alone, replacing the parent's instead of merging.
- `crates/goat2-host-core/src/mcp/remote_dispatch/thread_launch.rs`: a `modelSelection` naming the
  caller's own instance and model without `options` dropped the caller's options.
Observed: two of the four new host tests in `child_model_inherit_tests.rs` failed on the baseline
(same-instance model switch, launch without options); the other two pass before and after.

## Decisions
- Pure rules live in `crates/goat2-host-api/src/api/child_options.rs` (host-core production lines go
  down: ratchet 170288 -> 170284).
- Same instance, other model: carry only the options the new model's descriptors accept (id and
  value); none when its descriptors are unknown. Another instance: carry none. v1 resolveTarget does
  not carry across a model switch; this goes further for the "no silent effort drop" requirement.
- Remote: the peer's descriptors are unknown here, so a remote model switch carries none.
- Review r1 (P1): a keyed remote launch now pins its outbound selection on the pending receipt
  (`SentLaunch::pinned`, kept in the pending response JSON, no persisted struct change). Review r2
  (P1): a pin that cannot be written is taken back and the launch is refused (`not_available`, retryable).
- Release link: thin LTO internalizes std's weak `__isPlatformVersionAtLeast`, which static ONNX
  Runtime's CoreML objects need on macOS. `crates/goat2-memory/build.rs` links `libclang_rt.osx.a`
  for macOS static-ORT builds only, found in the Xcode developer folders without spawning a process
  (spawn ratchets).

## Active Branches/SHAs
| Branch | Owner | Scope | Tip |
|---|---|---|---|
| goat2_part4_p4f_release_profile_and_child_inherit | P4-F lane | this slice | see PR |

## Verification Proofs
- `cargo test --locked -p goat2-host-core -p goat2-host-api`: 1452 + 32 passed, 0 failed (final head).
- Targeted host-core (`remote_dispatch child_model_inherit bot_work_kind`): 93 passed; pin test passed.
- `cargo test --locked -p goat2-memory`: all suites passed.
- `cargo clippy -p goat2-memory -p goat2-host-core -p goat2-host -p goat2-host-api --all-targets --locked -- -D warnings`: clean.
- `cargo fmt --check`, `cargo metadata --locked`, `pnpm check:ratchets` (exit 0), `node scripts/check-discipline.ts origin/goat2 HEAD` (0 findings).
- macOS arm64 `cargo build --release --locked` of goat2-host (static ORT and `semantic-onnx-dynamic`),
  goat2-acp-mcp-bridge, goat2-screen-cell: links, no .dSYM, `goat2 --version` runs. Before the
  build.rs fix the static-ORT link failed under thin LTO; with `CARGO_PROFILE_RELEASE_LTO=false` it linked.
- NOT RUN: Linux (cargo zigbuild) and Windows (cargo xwin / MSVC) release builds; full release CI (`scripts/ci-full.sh`); Dev app packaging and signing.

## Open Gaps
- P2: stripped release binaries give symbol-less backtrace frames, and no dSYM/PDB is archived for symbolication.
- P2: remote model switches carry no options (peer descriptors unknown here).
