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
Class C4 (a verification secret is shown; a new CLI command and output). `goat2-host-cli`, and the window's QR builder in `apps/web/src/auth` (C-Gate R2).

| Layer | Change |
|---|---|
| Encoder | `src/qr.rs`: a port of Project Nayuki's QR Code generator (MIT, notice kept), the library the web vendors: byte mode, levels L/M/Q/H with the same boost, versions 1-40, the same mask choice. Pure, no dependency. |
| Terminal | `QrCode::to_terminal`: two module rows per line with half blocks, black on white through 256-color escapes (the same on dark and light themes), 4-module quiet zone. |
| Approval | `connect/join_qr.rs` `approval(meshJoin, now)`: only `pending_approval`, every field read as the host's `clean_str` hands it to the window and valid by `buildMeshJoinQrUri`'s rules (22-char challenge, 43-char key hash, safe ids, 12-64-char request id), the window's approver choice (`qrApproverNodeId ?? approverNodeId` if safe, else `queuedBy` if safe, else the mesh id), a QR that has not expired and lives at most 120 s (also with less than 60 s left, as the window keeps it), and a six-digit code; URI keys in the window's order. Anything else: no QR. The account id is not read: Pen's `meshJoin` never holds it (C-Gate R1). |
| Command | `goat2 connect join-qr`: `account.status`; not waiting for approval -> the state only, exit 0, no refresh. Without a person at the terminal -> the state only, nothing refreshed or shown. Only a missing challenge or expiry, or a QR with <= 25 s left, is replaced: one `account.join.qr.refresh` (mutation timeout), after "Asking for a new approval QR..." on the terminal. Pen rotates the challenge, request id, expiry and code together, so the new QR is read from that reply alone, never completed from the old status. Any other fault, or a refresh without a valid QR -> `join_qr_unavailable`, nothing rotated for it. |
| Disclosure | The QR and the code are written to stderr only when a person is at the terminal: not `--json`, stdin and stderr terminals (the `ssh add` rule), and not a GOAT thread's shell (`THREAD_CREDENTIAL_ENV_VARS`, e.g. `GOAT_THREAD_ID`, which GOAT sets for every agent thread; the host's own variables are scrubbed from agents, so they cannot tell). The outcome on stdout (human or `--json`) is `{state, expiresAt?, shownOnTerminal}`: never the code or the challenge. Every failure is a fixed message chosen from the error kind (rate limit recognised by `qr_rate_limited`); Pen's text is never passed on. Nothing is logged. A terminal is not a private screen: a shared screen or a session log can keep the code beyond its 120 s, and the terminal text says so. |
| Window | `apps/web/src/auth/meshJoinQrUri.ts` `buildSafeMeshJoinQrUri` (moved out of `AccountMeshJoinPanel.tsx`) no longer requires an account id. The window drew the #5402 QR only with `meshJoin.accountId`, which Pen never sends: `AccountMeshJoinStatus` has no such field, and while a join waits the top-level account id is empty too (the joining account is saved only once admitted, `account_join.go`), so the desktop window never drew its QR against a real Pen. The golden generator imports this function. Fake scene `auth-gate-mesh-pending-qr` is Pen's shape. |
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
- 2026-12-13 (A-Gate R1 on `53abe56aad5`, gpt-6.1-terra xhigh, BLOCK 2 P1 / 4 P2), all taken into the plan above:
  P1 Pen error text could carry the code or challenge (`map_pen_error` passes it on) -> fixed messages per error kind;
  P1 merging a partial refresh over the old status could pair an old challenge with a new code (Pen rotates them together,
  one wrong code burns the challenge) -> the refresh is read whole; P2 a call without a terminal could rotate a QR it cannot
  show -> no refresh without a terminal; P2 the pseudo-terminal residual -> stated and shown on the terminal; P2 parity ->
  golden URI cases for 26-120 s left, 121 s, expired, the approver choices and a display-only request id, each checked
  against the phone's `classifyApproveQrPayload`; P2 timeout -> `account.join.qr.refresh` takes the mutation timeout.
- 2026-12-13 (C-Gate R1 on `2ce95813079`: grok-4.7 xhigh BLOCK, claude-opus-5-5 xhigh BLOCK, the same P1): Pen's
  `AccountMeshJoinStatus` has no `accountId` (`account.status` puts it beside `meshJoin`, a refresh answers the object
  alone), so requiring it meant no QR on a real Pen and a rotated challenge on every run; the fixtures had the web codec's
  shape. Fixed: `approval` no longer reads it, every fixture is Pen's shape, and the window's host payload takes the account
  id from beside `meshJoin`. P2 fixed: no refresh for a fault a new QR cannot fix; a GOAT thread's shell is not a person's
  terminal. P3 fixed: countdown rounded up as the window does, a line while the refresh waits, `ssh -t` in the guidance,
  the help line in the others' form, the golden generator committed (`scripts/gen-cli-qr-golden.ts --check`) and a
  `docs/PROVENANCE.md` row. Left: the window's "waiting for <machine>" line is not repeated in the terminal.
- 2026-12-13 (C-Gate R2 on `51495e75193`, the last round: claude-opus-5-5 xhigh PASS, grok-4.7 xhigh BLOCK 1 P1):
  Grok P1: the output for a machine without a person at the terminal suggested `ssh -t <host> goat2 connect join-qr`; an
  agent running that gets a pseudo-terminal with no GOAT thread marker and the code in its transcript. Fixed (text only,
  no third round under the two-round rule): the guidance names no command, a test asserts no `ssh ` in it. Grok P2: the
  thread-marker comment overclaimed; it now says the marker only proves a GOAT thread's marker is set (Codex re-adds
  `GOAT_THREAD_ID`; other engines' commands run with pipes). Opus P2: R1's host fallback could not help, Pen leaves the
  top-level account id empty while a join waits; replaced by the window fix in the Window row, the host change removed.
  Opus P3 fixed: the generator imports the window's function. Left (P3): Claude and OpenCode shells carry no thread
  marker and are refused only because they run without a terminal.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_p15-9-join-qr` | P15-9 lane | unit 3 | baseline `efc938e8249` (2026-12-13) |

## Verification Proofs
RED on this branch:
- Pen's real shape (account id beside `meshJoin`), before C-Gate R1's fix: `a_live_qr_and_its_code_go_to_the_terminal...`
  FAILED "no refresh expected" (a live QR was rotated), the refresh tests FAILED `join_qr_unavailable` (4 failed, 6 passed).
- The window, scene `auth-gate-mesh-pending-qr` (Pen's shape, no account id), before the R2 fix: `draws the approval QR
  from a pending join in Pen's own shape...` FAILED in both vitest projects ("expected false to be true": no QR drawn).
- With one protection put back to the spike's behaviour:
- Pen error text passed on (`map_pen_error`): `failures_are_fixed_messages_that_never_echo_pen` FAILED
  "123456 in pen_not_running code 123456 for challenge ...".
- Refresh merged over the old status: `a_refresh_is_taken_whole_or_not_at_all` FAILED "a new challenge with the old request
  id and expiry: Applied ... shownOnTerminal: true".

GREEN (fresh, `2bad44cafa0`):
- `cargo test -p goat2-host-cli`: 110 passed (3 `qr::tests`, 12 `connect::join_qr::tests`, 1 output test new).
- `cargo clippy -p goat2-host-cli --all-targets -- -D warnings`: exit 0. `cargo fmt --all --check`: clean.
- `pnpm --filter @goat2/web exec vitest run src/auth src/settings/AccountSettingsPage.test.tsx`: 10 files, 76 tests passed.
- `e2e/account-auto-join.spec.ts` (Light and Dark, the new scene included): 2 passed.
- `pnpm -r typecheck`, `pnpm check:frontend --changed efc938e8249`, `pnpm check:i18n` (0 missing), `pnpm check:ratchets`,
  `node scripts/check-discipline.ts efc938e8249 HEAD` (0 findings), `node scripts/check-surface-parity.ts` (0 findings),
  oxlint on the changed TS, `node scripts/gen-cli-qr-golden.ts --check`: exit 0.
- AC5, independent decoder: the Rust encoder's symbols for the mesh URI (version 9, M) and a 1 KiB text (version 27, M),
  drawn to a PNG, decode back to the exact text with zxing (`zxing-wasm` 3.1.8, local check).
- The built `goat2` on a scratch data dir with no Pen: `--help` lists `connect join-qr`; `connect join-qr` and `--json` answer
  `pen_not_running` with the fixed message (exit 1); an extra argument answers the usage error.

NOT RUN: a real headless machine waiting for approval scanned by a phone (needs a second account machine and a phone);
a screenshot of the terminal QR scanned by a phone camera.

## Open Gaps
- `goat2 connect status` does not point to `join-qr` (its JSON is a contract; a later change can add the state).

