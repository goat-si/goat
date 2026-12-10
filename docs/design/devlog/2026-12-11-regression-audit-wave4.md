# Regression and security audit, wave 4 (2026-12-11)

Scope: the PRs merged as #5125-#5135 on `goat2` (audit base `a167c2cf84`), with weight on #5133 (SignPath Windows
release), #5131 (native forge router and HTTP client), #5130 (DirectCDP on Windows 11), #5132 (native Slack runtime),
#5135 (native Cursor driver) and the refactor and fix PRs #5126, #5128, #5129 and #5134. Four read-only slices ran on
Codex `gpt-6.1-terra` (high), one per area; the lead traced every P0/P1 candidate before accepting or downgrading it.
Four extra candidates sent by the wave coordinator (corpus spot-check #2) were traced the same way.

## P1 fixed

**Native Cursor answered `cursor/ask_question` in the wrong shape.** `crates/goat2-engine-cursor/src/ext.rs` answered with
`answers` as a map keyed by question id (`{"q":["a"]}`) and discarded any text that matched no option, while the
question offered free text (`allow_custom_answer: None`). Cursor's schema is a list of
`{questionId, selectedOptionIds, freeformText?}` entries: `AskQuestionResult.Answer` (`question_id`,
`selected_option_ids`, `freeform_text`) in the `@cursor/sdk` 1.5.7 npm package, matching the third-party ACP notes
that document the nested `outcome` envelope. Inferred from that schema (no live `cursor-agent` session ran): with
`GOAT2_CURSOR_NATIVE=1` Cursor could not read the user's choice, and typed text was lost before it left GOAT. Fix: one
list entry per answered question in question order, option ids matched before labels, unmatched non-blank text sent as
`freeformText`. Review (Terra, high): APPROVE; text equal to an option label still counts as that option because the
shared client submits choices and typed text as plain strings (P2, needs a contract change).
RED first: `ext::tests::answers_are_a_list_in_question_order_and_keep_free_text`
and the updated `asks_with_option_ids_and_supports_cancel` failed on the base with the map shape and the dropped text;
`tests/acp.rs` `ask_question_is_a_user_input_request_answered_in_cursors_envelope` pinned the old shape and now pins
the list. `cargo test -p goat2-engine-cursor`: 21 unit + 16 ACP tests pass; `cargo fmt --check` and
`cargo clippy --all-targets` clean for the crate.

## Candidates downgraded (traced, not P0/P1)

- **#5133, published release may ship unsigned Windows parts** (slice A, reported P1). Documented policy, not a
  regression: `isSigningEnforced` (`scripts/release/windows-signing.ts`) blocks only dry runs or
  `GOAT2_SIGNPATH_REQUIRED=on`; `docs/operations/windows-signpath.md` (variables table and failure matrix) says an
  unset `GOAT2_SIGNPATH_REQUIRED` ships unsigned parts with a warning, as #5108 and GOAT 1's nightly
  (`GOAT_DESKTOP_SIGNED: "false"`) did. Owner action: set `GOAT2_SIGNPATH_REQUIRED=on` once releases sign 6/6 reliably.
- **#5132, `start` racing runtime `close` leaves a socket running** (slice C, reported P1). `Runtime::start`
  (`slack_native/ops.rs`) removes the old connection and inserts the new one in two lock sections with no await between
  them; `Runtime::close` runs only from `SlackHelperSlot::close` at host shutdown (`slack_bridge.rs`). A start that
  wins that microsecond window keeps a socket until the process exits, and it cannot hand messages to the host
  (`hand_off` refuses once the runtime is closed). The wider window (during `apps.connections.open`) is closed:
  `Sidecar::start` checks `can_continue()` again before spawning the supervisor. P2: check `closed` under the
  connections lock when inserting.
- **#5132, Socket Mode ACK after the host handoff** (coordinator). Not a defect: `hand_off_decision` is bounded by
  `ack_timeout` = `DEFAULT_ACK_TIMEOUT` 2500 ms (`slack_native/sidecar.rs`), inside Slack's 3 s window, and an unACKed
  envelope is redelivered by design.
- **#5132, Web API client follows redirects** (coordinator). P2: `SlackHttp::api` uses `Policy::default()` (file and upload
  clients use `Policy::none()`). reqwest drops `Authorization` on a cross-origin hop and Slack's API base does not
  redirect; switching to `Policy::none()` is hardening.
- **#5131, `retry_at` parses only integer `Retry-After` and has no upper clamp** (coordinator). P2: true
  (`forge/native/http.rs` `retry_at`), but no provider has a native backend yet (every registration in
  `forge/native/providers.rs` returns `None`), so no request reaches it. Fix with the first native provider: accept
  HTTP-date and clamp to a maximum wait.
- **#5133, `node.exe` Authenticode** (coordinator). P2: `--authenticode-scopes` covers only what SignPath swapped in
  (cli, desktop-exe, installer). The bundled `resources/node/node.exe` is the hash-pinned official Node build
  (`scripts/release/fetch-server-runtime.ts`), which carries the vendor's own signature; adding a scope that verifies
  it would catch a pin pointing at an unsigned build.

## Other P2/P3

- #5133: the child request id is `run_id-attempt` and the handoff fallback can pick a matching run by title and SHA
  without actor or dispatch identity (`scripts/release/windows-handoff.ts`); a second manual dispatch can add a
  duplicate signing request but cannot substitute other code (same commit and permitted ref are required).
- #5131: `ForgeHttpClient` has no destination allow-list (HTTP, IP literals, private ranges, any port accepted;
  `http.rs`), request `Debug` prints the path, and the 30 s timeout is per attempt with no overall retry deadline.
  Unreachable today; must be settled before the first native provider ships.
- #5130: the Windows orphan test counts only processes whose command line holds the profile marker
  (`crates/goat2-host-screen/src/direct_cdp/process_tests.rs`).
- #5132: every disconnect reason except `link_disabled` reconnects at once (`slack_native/socket.rs` `on_disconnect`),
  so repeated `refresh_requested` notices can loop fast; socket writes and the close frame await outside the
  cancellation select; the TS bridge awaits a revocation handler where Rust emits and continues.
- #5135: `CURSOR_CONFIG_DIR` checks only the final path component (`args.rs`), where Grok slots check ancestors; the
  Grok refusal relies on the identity reported at `initialize`, after the binary already runs; dashboard usage
  ignores a host-inherited `CURSOR_API_KEY` that the probe recognises (`usage.rs` vs `probe.rs`).

## Invariants checked and holding

- #5133: child jobs and matrix run on GitHub-hosted runners only; the parent binds the child by workflow path, event,
  repository, commit, ref and request title and downloads by run id; the handoff rejects changed hashes, missing,
  unlisted or duplicate files, links and directories; a part counts as signed only after Authenticode verification.
- #5131: `GOAT2_FORGE_NATIVE` unset, blank or `none` keeps the helper; unknown values refuse with no silent fallback;
  redirects are off; error strings carry no body or URL; the body cap counts received bytes, independent of
  `Content-Length`.
- #5130: the child starts suspended and joins a kill-on-close job before resuming, with no breakaway flags; the profile
  directory name is generated and creation fails on an existing path.
- #5132: `GOAT2_SLACK_NATIVE` defaults off; self, bot, foreign-workspace, external-user and unlisted-channel messages
  are filtered and host admission checks lease and linked user; envelope claims are check-and-insert under one lock with
  a bounded record; tokens are zeroized, hidden from `Debug`, and redacted (`xox*`, `xoxe.`, `xapp-`, Bearer,
  Authorization, `ticket=`).
- #5135: `GOAT2_CURSOR_NATIVE` takes only `1/true/yes/on`; pending Cursor questions are drained on interrupt and
  teardown; `cursor/create_plan` answers the nested `{"outcome":{"outcome":"accepted"}}` envelope.
- #5134: usage is projected before the activity check and flushed before the turn is removed. #5129: navigation
  requires the caller's own ready lease; the cua-driver source ref is pinned.

NOT RUN: Windows execution of #5130 (Job Object, junction and deletion races), live GitHub Actions dispatch and SignPath
signing for #5133, live Slack Socket Mode and the shutdown race for #5132, a live `cursor-agent acp` session for #5135
(no binary on this machine; the answer shape rests on the `@cursor/sdk` 1.5.7 schema), DNS-rebinding and
decompression-bomb probes for #5131, and a full move-by-move comparison of the #5126/#5128 splits.
