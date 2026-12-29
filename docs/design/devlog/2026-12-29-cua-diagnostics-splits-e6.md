# Split the CUA observe and guard files and the diagnostics storage files

Seven production files were over 1,000 lines. Each is now a small parent with child modules, and a picture the driver
answered with is retired by a drop guard unless something admits it.

Base: `goat2` `4bc33b8cce`. Branch: `feat/cua-diagnostics-monolith-splits-and-raii`.

| File | Before | After | Child modules |
|---|---|---|---|
| `crates/goat2-host-cua/src/cua/engine/observe.rs` | 1,012 | 404 | capture, admit, tree, privacy |
| `crates/goat2-host-cua/src/cua/desktop/observe/run.rs` | 1,017 | 807 | depth, diff, screenshot, windows |
| `crates/goat2-host-cua/src/cua/desktop/guards.rs` | 1,027 | 69 | elements, clipboard, send, input, admission |
| `crates/goat2-host-diagnostics/src/storage.rs` | 2,104 | 158 | types, scan, tickets, compact, removal |
| `crates/goat2-host-diagnostics/src/strays.rs` | 2,018 | 393 | types, ps, args, classify, monitor |
| `crates/goat2-host-diagnostics/src/storage_hygiene.rs` | 1,696 | 366 | audit, confined |
| `crates/goat2-host-diagnostics/src/reclaim/mod.rs` | 1,120 | 274 | report, moves, pass, names, offer |

## The capture guard

`UnadmittedCapture` (`engine/observe/admit.rs`) comes with every picture `capture_window` returns. Dropping it hides the
overlay with the recorded reason and then retires the capture: `latest_screenshot` and its region, `snapshot_id`, and the
kept window reads. Only `admit()` keeps the capture, and it is called after the last stop check. The eight hand-written
exits are gone.

The order before and after the driver call is the same as before: overlay hide confirmed, driver cursor hide confirmed,
driver call under `SecureWatch`, verdict, redaction, stop check, restore, delivery.

One case is stricter than before. The guard is armed before the wait that follows a lost driver connection, so a call
cancelled during that wait now retires its capture too. A delivery or strict display-layout error after admission behaves
as before.

## Decisions

- `goat2_host_kit::anchored::is_plain_name` is private and accepts dot files, so it could not replace the copy in
  `storage.rs` directly. The copy is deleted. The trash check uses the public `anchored::plain_names` and still refuses dot
  names, because the cleanup keeps its own entries in the trash under dot names. A table test pins this. On Windows, where
  trash is only reported, a name that Windows itself does not allow is no longer listed.
- The wrapper-command table stays in `strays.rs`, because `scripts/lib/os-side-effect-allowlist.ts` names that path.
- The dirfd code in `storage_hygiene/confined.rs` moved unchanged, except that the two stat-time conversions became one.
- `scripts/ratchets.json` was out of scope, so its ceiling still has to be lowered by its owner.

## Size

Repeated blocks went away (capture exits, eviction cleanup, cursor-session recovery, ticket changes, refusal and result
literals, folder checks, stray home checks). The seven files and their modules still grew in total, because each new file
brings its own header, imports and function signatures.

## Verification

On macOS (Apple silicon), on the final code:

- `RUST_TEST_THREADS=4 cargo test --locked -p goat2-host-cua -p goat2-host-diagnostics`: 1,321 and 206 passed, 0 failed, 7
  ignored. The base had 1,319 and 205 passed with the same 7 ignored. No test was removed.
- With the retirement in the guard switched off, `a_capture_that_ends_without_admission_is_retired` fails.
- `cargo clippy --locked --all-targets` for both crates with `-D warnings`, and `cargo fmt --all -- --check`: clean.
- `pnpm check:ratchets`: passes. `rust-file-lines-over-1000` is 110; the seven files are no longer counted.
- `python3 scripts/check-layers.py --manifests`: 0 violations. `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- No `.dSYM` bundle in `target/debug/deps`. No change under `crates/goat2-host-core`.
- NOT RUN: builds or tests on Linux and Windows (no such target is installed on this machine).
- NOT RUN: a live capture through the packaged app.

## Review

Plan audit and two rounds of independent C4 review (`gemini-4-hydrogen`, high). Round 1 found one P1: imports in
`storage/unit_tests.rs` that only Unix tests used would have failed a Windows build with warnings as errors. Fixed in
`e7f4c18788`. Round 2 passed with no open finding.
