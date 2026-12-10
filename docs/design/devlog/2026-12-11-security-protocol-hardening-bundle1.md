# Security, protocol and correctness hardening, bundle 1

## Goal

Close the remaining P0/P1 findings of the bundle in one reviewed pull request against `goat2`.
Every fix starts from a failing test on the real behaviour:

1. The Changes panel's `git_apply_patch` refuses symlink and submodule entries and every
   spelling of a `.git` folder before git runs, and the hunk menu's Undo cannot race another
   `gitApplyPatch`.
2. The OpenCode runtime never sends its server password as cleartext HTTP to another machine.
3. A plan the Cursor agent proposes waits for the person's decision instead of being accepted for
   them, and Plan interaction selects the session's planning mode.
4. Forge and Slack transport edges: the Origin bearer stays on its API prefix, `Retry-After`
   parses HTTP dates and is bounded, the Slack Web API client does not follow redirects, the
   Socket Mode ACK decision stays inside Slack's 3 s window, and a refreshed profile OAuth token
   is not overwritten by an older system copy.

## Baseline & Audit Evidence

Baseline `origin/goat2` at `669d0d4ec0` (2026-12-11). Findings read from code at that commit:

- `crates/goat2-host-forge/src/forge/git_actions/apply_patch.rs`: `checked_path` refused `.git` only
  as the first segment, `:` only as a drive letter, and no mode lines were inspected.
- `apps/web/src/v1/seam/goat2/changes/HunkActionsMenu.tsx`: `undo()` ran without the `busy` guard
  that `run()` used.
- `crates/goat2-engine-opencode/src/runtime/http.rs`: `Http::new` attached Basic auth to any
  `http://` URL.
- `crates/goat2-engine-cursor/src/ext.rs`: `cursor/create_plan` was answered
  `{"outcome":{"outcome":"accepted"}}` unconditionally; `flavor.rs` always chose `agent`.
- `crates/goat2-host-forge/src/forge/native/providers/cursor_origin/transport.rs`: the bearer was
  attached to whatever path the caller passed.
- `crates/goat2-host-forge/src/forge/native/http.rs`: `retry_at` read only delta seconds and had no
  upper bound.
- `crates/goat2-host-channels/src/slack_native/web_api.rs`: the Web API client used the default
  redirect policy.
- `crates/goat2-host-channels/src/slack_native/sidecar.rs`: the handoff wait that gates the ACK had a
  1 ms floor and no ceiling.
- `crates/goat2-engine-acp/src/agents/antigravity_auth.rs`: `sync_system_login_file_into_profile`
  overwrote the profile token whenever the bytes differed.

Observed on the baseline (command run on `669d0d4ec0` with no bundle change):
`cargo test -p goat2-host-forge --lib cursor_origin` fails
`cursor_origin_answers_every_recorded_helper_rpc_alike` and
`activity::tests::empty_activity_matches_recorded_requests` (concurrent reads arrive at the
replay server in a different order than recorded). Fixed in this bundle because it blocks the
forge test gate.

## Decisions

- Patch refusals happen in `patch_paths`, before `ensure_repo_root`: a refused patch never starts
  git. Modes `120000` and `160000` are refused on `new file mode`, `deleted file mode`,
  `old mode`, `new mode` and the unchanged-mode `index` line. A segment names `.git` when, after
  trimming trailing dots and spaces, it equals `.git` in any case or is `GIT~<digits>`. Any `:`
  in a path is refused.
- The hunk menu keeps a synchronous in-flight ref beside the `busy` state: the toast keeps the
  Undo handler of the render that showed it, so a state read there would be stale.
- Cleartext Basic auth is allowed only for the exact hosts `127.0.0.1`, `[::1]` and
  `localhost`; other loopback spellings count as remote. The refusal is a new
  `HttpError::InsecureCredentials`, classified as a definite rejection.
- A proposed plan becomes a `ReviewPlan` request: the plan is projected, then held as a required
  Accept/Reject question; Accept and Reject reach the agent as `accepted`/`rejected`, a dismissal
  or any other answer as `cancelled`. Plan interaction selects an advertised `plan` mode, then
  `ask` for this provider only; the default agent path and the full-access default are unchanged.
  Two existing tests that asserted automatic acceptance were changed because that was the defect.
- The Origin transport refuses dot segments (also percent-encoded) and any canonical URL off
  `/v1/origin/` before building the request. Its fixture paths moved under that prefix.
- `Retry-After` accepts delta seconds or an HTTP date; every retry time (seconds, date, reset
  header) is capped at 300 s from now and a past date means now. Two existing expectations with a
  far-future reset now expect the cap.
- The Slack Web API client uses `Policy::none()`; a 3xx is an error and the bearer never reaches
  the redirect target.
- Socket Mode keeps ACK-after-commit (an early ACK would lose a message the host failed to
  commit). The handoff wait is capped at the 2.5 s default, which leaves about 0.5 s of Slack's 3 s
  window for routing before the wait starts and for the socket send after it; no configured
  handoff timeout can stretch it further. Dedup across a redelivery or restart is the host's: it admits each
  message once under its team/channel/ts key before the ACK
  (`crates/goat2-host-core/src/channels/slack_runtime/flow.rs`).
- The system-to-profile token sync keeps the profile copy when both carry the same non-empty
  `refresh_token` and the profile's `expiry_date` is later. A different refresh token (a possible
  account switch) still wins. A rotated refresh token for the same account is not recognised.
- The forge replay server matches each request to the earliest unused exchange with its method,
  path and query; repeats of one request keep recorded order and every exchange stays required.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| bundle branch (this PR) | bundle 1 lane | items 1-4 + replay fix + devlog | see PR head (2026-12-11) |

Commits on the bundle branch, in order: `42dc72f2b1` (item 1), `824dffcdea` (item 2),
`8d38cff8a5` (item 3), `e7d2cb75e1` (4a), `3c73cef3f8` (4b), `81d9cca8c3` (4c), `babc12d2f2`
(4e), `479effbf54` (4d), `28913c90a7` (replay fix), then this entry.

## Verification Proofs

Failing before each fix (observed):

- `apply_patch_tests::symlink_and_gitlink_modes_are_refused_before_git_runs` and
  `nested_and_disguised_git_folders_are_refused_before_git_runs`: `NotRepository` (the patch
  reached git) instead of `InvalidRequest`.
- `HunkActionsMenu.test.tsx` "sends one Undo at a time and holds hunk actions until it lands":
  two `unstage` frames sent, expected one.
- `runtime::http::tests::a_password_never_travels_over_cleartext_http_to_another_machine`:
  `http://example.test:4096` with a password was accepted.
- `ext::tests::plan_requires_explicit_approval_and_cancels_invalid_answers`: "plan must wait for
  user approval"; `plan_interaction_selects_advertised_ask_mode`: "This ACP agent does not
  advertise a Plan session mode."
- `origin_transport_rejects_paths_outside_origin_without_sending`: "no request must be sent".
- `retry_after_date_and_all_delays_are_bounded`: `None` for a valid HTTP date;
  `origin_retry_after_date_and_reset_are_bounded`: `None` for a past date.
- `web_api_rejects_redirect_without_sending_bearer_to_target`: the bearer reached the target once.
- `system_login_sync_does_not_overwrite_a_refreshed_profile_token`: the older system token
  replaced the newer profile token.
- `inbound::a_slow_handoff_never_holds_the_ack_past_slacks_window` (handoff configured at 10 s):
  no ACK-or-redeliver decision within the harness wait.

Passing after, on the bundle head: see the pull request's verification section for the exact
head and the command list (fmt, clippy `-D warnings` on the six touched crates, `cargo test` on
`goat2-host-forge`, `goat2-engine-opencode`, `goat2-engine-cursor`, `goat2-host-channels`,
`goat2-engine-acp`, the hunk menu unit and browser tests, `pnpm -r typecheck`,
`pnpm check:ratchets`, `pnpm check:parity`, `pnpm check:i18n`, `scripts/check-discipline.ts`).

NOT RUN: live provider sessions (OpenCode, Cursor, Slack, Origin), the packaged app, Windows and
Linux runs, load or flake proofs, `goat2-host-core` Slack runtime tests.

## Open Gaps

- P2 (review round 1): the hunk menu's in-flight guard is per mounted file menu. An Undo from one
  file's toast and an action in another file's menu (or in a menu remounted after a refresh) can
  still overlap; each patch still runs `git apply --check` first. Next step: hold the guard at the
  Changes panel or repository level and test it across unmount and remount.
- P2: the profile token sync cannot tell a rotated refresh token for the same account from an
  account switch; it prefers the system copy then. Next step: compare an account identifier if the
  token file carries one.
- P3: `Retry-After` dates use RFC 2822 parsing (IMF-fixdate); the obsolete RFC 850 and asctime
  forms are not parsed and fall back to the reset headers.
