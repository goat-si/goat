# P15-9 unit 3: a headless machine shows its mesh-join approval QR in the terminal

## Goal
A machine reached over SSH (no GOAT window) that signed in with `goat2 connect login` and now waits for the owner's
approval to join the mesh shows what the #5402 window shows: the `goat2-approve:mesh/v1` QR to scan with the GOAT app on a
phone already in the mesh, the six-digit code to type there, and when the QR expires. One new command:
`goat2 connect join-qr`. Units 1-2 of P15-9 (relayed thread views follow a direct promotion; alwaysOn classification) are
in #5780 and share no code with this unit.

## Baseline & Audit Evidence
Baseline `origin/goat2` `efc938e8249` (2026-12-13). Observed by reading code:
- `goat2 connect status` (`crates/goat2-host-cli/src/connect/status.rs`) asks Pen `account.status`; the reply carries
  `meshJoin` (as `crates/goat2-host-ws/src/account_pending_http.rs` `extract_mesh_join` reads it: `state`, `qrChallenge`,
  `qrPubKeyHash`/`devicePubKeyHash`, `targetMeshId`, `accountId`, `qrExpiresAt` (ms), `qrRequestId`/`requestId`,
  `qrApproverNodeId`, `queuedBy`, `qrVerifyCode`). No CLI command reads it.
- A fresh challenge comes from Pen `account.join.qr.refresh` (`post_join_qr_refresh`, same file, with the mutation timeout).
- The window builds the URI with `buildMeshJoinQrUri` (`packages/shared/src/qrApproval.ts`) through `buildSafeMeshJoinQrUri`
  (`apps/web/src/auth/AccountMeshJoinPanel.tsx`: approver falls back to `queuedBy`, then the mesh id; `accountId` required)
  and draws it with the vendored Nayuki encoder (`packages/shared/src/qrCode.ts`, MIT) at level M; it offers a new QR when
  the old one expired or has 25 s or less left.
- No Rust QR encoder exists in the workspace (`Cargo.lock`).
- The design rule for the code (`docs/design/devlog/2026-12-12-mobile-qr-mesh-join-and-temp-web-login.md`, T1/T3): never in
  the QR, never in logs, shown only on the requesting screen; one wrong code burns the challenge.
- The CLI already decides "a person at a terminal" for `goat2 ssh add`'s trust prompt (`crates/goat2-host-cli/src/cli/mod.rs`):
  not `--json`, stdin and stderr both terminals.

## Plan
Class C4 (a verification secret is shown; a new CLI command and output). One crate: `goat2-host-cli`.

| Layer | Change |
|---|---|
| Encoder | `src/qr.rs`: a port of Project Nayuki's QR Code generator (MIT, notice kept), the library the web vendors: byte mode, levels L/M/Q/H with the same boost, versions 1-40, the same mask choice. Pure, no dependency. |
| Terminal | `QrCode::to_terminal`: two module rows per line with half blocks, black on white through 256-color escapes (the same on dark and light themes), 4-module quiet zone. |
| Approval | `connect/join_qr.rs` `approval(meshJoin, now)`: only `pending_approval`, every field valid by `buildMeshJoinQrUri`'s rules (22-char challenge, 43-char key hash, safe ids, 12-64-char request id, account id present), the approver fallback of the window, a QR that has not expired and lives at most 120 s, and a six-digit code; URI keys in the window's order. Anything else: no QR. |
| Command | `goat2 connect join-qr`: `account.status`; not waiting for approval -> the state only, exit 0, no refresh; QR missing, expired or <= 25 s left -> one `account.join.qr.refresh` (mutation timeout), merged over `meshJoin`; still no valid QR -> error `join_qr_unavailable`. |
| Disclosure | The QR and the code are written to stderr only when a person is at the terminal (the `ssh add` rule). The outcome on stdout (human or `--json`) is `{state, expiresAt, shownOnTerminal}`: never the code or the challenge. Nothing is logged. An automation that drives a pseudo-terminal counts as a terminal; the code lives at most 120 s and one wrong entry burns it. |
| Help | `goat2` usage lists `connect join-qr`; the human output says to run it again for a new QR, or to run it in a terminal. |

## Acceptance criteria and proving commands
- AC1: every module of the encoder's symbol equals the web encoder's for the same text and level (golden matrices from
  `packages/shared/src/qrCode.ts`: the mesh URI at M, Q and H, short text at L and M (boosted to Q), a 1 KiB text at version
  27), with the same version, mask and boosted level; the terminal text reads back as the same modules; version 40 capacity.
  `cargo test -p goat2-host-cli qr`.
- AC2: the URI equals `buildMeshJoinQrUri`'s for the same fields (golden); each invalid field, a past or too-far expiry,
  another state and a bad code give no QR. `cargo test -p goat2-host-cli join_qr`.
- AC3 (disclosure): with a terminal the QR and the code reach it; without one nothing is written; the outcome never holds the
  code or the challenge.
- AC4: an expired or nearly expired QR is replaced once; a live one is not; not waiting -> no refresh; a refresh without a
  valid QR is an error and shows nothing.
- AC5: the symbol decodes back to the URI with an independent decoder (zxing, local check recorded in the PR).
- Gates: `cargo fmt --check`, `cargo clippy -p goat2-host-cli --all-targets -- -D warnings`, `cargo test -p goat2-host-cli`,
  `node scripts/check-discipline.ts`, `pnpm check:ratchets`.

## Decisions
- 2026-12-13 (lane): a new command, not `connect status`: status is a read and its JSON (`ConnectStatus`) is a contract; the
  QR needs a refresh (a Pen mutation) and must never reach JSON.
- 2026-12-13 (lane): port the encoder rather than add a crate: the web already vendors the same MIT library, so both sides
  draw the same symbol and the golden test can compare module by module.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_p15-9-join-qr` | P15-9 lane | unit 3 | baseline `efc938e8249` (2026-12-13) |

## Verification Proofs
NOT RUN: everything (plan only).

## Open Gaps
- `goat2 connect status` does not point to `join-qr` (its JSON is a contract; a later change can add the state).

