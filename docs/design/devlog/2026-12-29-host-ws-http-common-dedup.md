# Shared HTTP surface for goat2-host-ws

## Goal

Fifteen HTTP handlers of `crates/goat2-host-ws` each had their own copy of the token check, the CORS preflight, the
no-store headers, the error body and the reading of a peer's answer. They now share one module, and the two handler
files over 1,000 lines are split. Clients see the same answers as before, with one addition named below.

## Baseline & Audit Evidence

- Baseline `fe74019ce3b` (2026-12-29). `connectors_http.rs` 2,722 lines, `media_gen_http.rs` 1,218 lines.
- Observed on the baseline, before any change:
  - `ws_remote::remote_projects::tests::the_owner_answers_its_projects_with_its_secrets_redacted` fails with the
    default macOS `TMPDIR` ("A sensitive workspace root requires an exact host acknowledgement.") and passes with a
    `TMPDIR` in the home folder.
  - `files::ws::tests::subscribe_workspace_updates_coalesce_in_bounded_slot_without_losing_final_state` fails in 4 of
    40 runs. It waits 500 ms for a file watcher.

## Decisions

- `http_common.rs` has the trait `HttpSurfaceGuard` (guard, token, error shape, words of the 401) and `preflight`,
  `finish_no_store`, `check_bearer_auth`, `error_json`, `read_bounded_json`, `finish_peer_json` and
  `relay_peer_json`. Each surface implements the trait by hand, so a reviewer sees where the guard is None.
- Three error shapes stay apart: `{"error":{"code","message"}}`, `{"code","message"}` and an empty body. Other bodies
  (the shared 413, fleet, the report 422, media `retryable`) stay with their surface.
- A surface with a guard but no token lets nobody in. Before, a missing token meant no check. No router is built that way.
- The peer policies stay different on purpose. Avatars and media pass a peer's 403 on, the Chrome bridge and Aside say
  `remote_forbidden` themselves, and Aside passes other bodies on byte for byte.
- The stage routes `foreground`, `place` and `restore` still name no origin, so they do not use `finish_no_store`.
- `connectors_http.rs` stays where it is and gets `connectors_http/handlers.rs`. A `mod.rs` would have changed the
  `#[path]` of five sibling files.
- `account_http.rs` keeps the primitives, and the siblings outside this change keep the names `check_auth` and
  `finish` through imports. No local copy is left behind them.
- The wire scan (`tests/route_wire_classification.rs`) is not loosened. Every route file still shows its own evidence.

## Wire change

Every CORS preflight answer and the 401 of `/help/docs` now also carry `Cache-Control: no-store`, `Pragma: no-cache`
and `X-Content-Type-Options: nosniff`.

## Active Branches/SHAs

| Branch | Scope | SHA |
|---|---|---|
| `feat/host-ws-http-common-dedup` | shared module, 15 handlers, two splits | `260f7a6631` |
| same | evidence fix after the wire scan and review round 1 | `a459a82b0a` |

## Verification Proofs

- Wire probe, one temporary test run on `fe74019ce3b` and `a459a82b0a`: 1,601 answers of the local UI, phone and peer
  routers (tokens, origins, oversized and malformed bodies, machine parameters, 35 shapes of peer answers). 1,344 are
  identical, 257 differ only by the headers under "Wire change".
- `http_common_tests.rs` fails when preflights lose no-store, when a missing token lets callers in, when a peer policy
  changes, when `finish_no_store` stops setting its headers, and when an error shape changes.
- Lines, without the new tests: 568 fewer. With them (355 lines): 213 fewer. Largest production file: 887 lines.
- On `a459a82b0a`: `scripts/disk-preflight.sh`, `cargo fmt --all -- --check`, `cargo clippy --locked --all-targets -p
  goat2-host-ws -- -D warnings` and `cargo test --locked --no-fail-fast -p goat2-host-ws` (854 passed, 1 ignored, `TMPDIR` in
  the home folder) exit 0. `pnpm check:ratchets`, `scripts/check-layers.py --manifests` and `scripts/check-discipline.ts
  origin/goat2 HEAD` pass. No `.dSYM`, no changed line in `goat2-host-core`.
- Plan audit and review by `gemini-4-hydrogen` (high). The plan audit had 0 blockers. Review round 1 found one P1 (two
  route files without no-store evidence, which the wire scan had also failed on), fixed in `a459a82b0a`. Round 2: PASS. One P3
  is left as a documented contract: the type `Refused` does not itself prove that an answer was finished.

## Open Gaps

- NOT RUN: the probe left out calls that touch the machine (Chrome bridge install and uninstall, Aside discovery, Open
  VSX, media generation). Their own tests cover them, except Open VSX and generation, which need the network.
- `node scripts/check-ratchets.ts --lower` can lock in five improved ratchets. It edits a file outside this change.
- The two baseline test failures above need their own fix.
- `mcp_oauth_relay.rs`, `media_gen_library_http.rs` and the account handlers still have refusals that could use the
  shared functions.
