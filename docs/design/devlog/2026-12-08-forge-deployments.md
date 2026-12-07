# PR deployments and environment reviews

## Goal and baseline
GH-28 reads GitHub deployments for the current PR head and allows authorized reviewers to approve or reject waiting deployments. Started from `ac7deec63830ce2b9c656ae5b913f0ae30f4ddb7` on `goat2`.

The GOAT 1 `origin/dev` tree has no `pending_deployments` or `current_user_can_approve` implementation. The run-association checks follow GOAT 2's existing `apps/forge-helper/src/drivers/github-cancel-run.ts`; endpoint fields follow GitHub's REST workflow-runs and deployments documentation. No T3 Code or Orca source text was copied.

## Decisions
The new `pull_request_deployments` panel method is separate from the existing workflow-run response. A peer must advertise `ui_remote_panels.pr_deployments/1` before either that read or a review action is sent; older peers get a pre-dispatch `remote_outdated` refusal. The helper bounds deployments, waiting runs, pending environments and status reads, and returns the observed head for the panel to compare against the displayed PR head. Environment links are HTTPS only. Review actions require a fresh host capability and expected head, and the helper re-reads the run and pending environments before a single non-replayed POST. A lost or malformed POST response is an unknown outcome.

The protected assets are the admitted GitHub account and deployment approval authority. Browser inputs, helper replies, GitHub data and peer frames cross trust boundaries: each is validated, the account stays pinned, and the host checks fresh capability and head before dispatch. The helper verifies repository, head repository, branch, allowed event, run and each environment's reviewer eligibility; duplicate environments and failed reads refuse before the POST. It re-reads the head immediately before dispatch. GitHub's review endpoint has no expected-head parameter, so a move between the final read and POST remains possible; the confirmation states this. A stale panel response is rejected by its returned head.

## Verification in progress
The helper regression first failed because the driver did not exist; the host admission test first failed on the unsupported action; the browser regression first failed because the panel did not exist. The helper unit and adapter tests subsequently passed, the focused host tests passed, and the browser panel tests passed. The demo Playwright run exercised approval after confirmation and captured `gh28-deployments.png` and `gh28-confirm.png` in lane scratch. Vite logged a ResizeObserver loop warning, repeated demo PR key warnings and unresolved optional `use-sync-external-store` optimize-dependency warnings during that passing run.

## Combined integration verification
Rebased onto `1e70465cf24d2f499162140ebd015399427b61dc`, preserving GH-27 workflow dispatch and its exact demo action list. Contract generation passed 6, roundtrip passed 44, and the full contracts crate suite passed; recursive typecheck, ratchets, v1-lift, formatting, touched-crate clippy, and host/core test compilation passed. The helper deployment and workflow-dispatch tests passed, as did their real-adapter tests. Browser tests for deployments, workflow runs and required checks passed 18; fake-host unit tests passed 30. The full host-forge suite passed 414, and host forge wiring passed 70. The old-peer refusal test and scoped peer-frame test both passed. The demo Playwright approval flow passed again and the screenshots were refreshed.

NOT RUN: final integration-tip recheck, cross-platform host checks and workspace-wide tests.

On integration `a69162f1b132bc27e8381a731536542dd278669d`, host/core test compilation, host-core clippy and ratchets passed after the host-core module split; the complete host-forge suite passed 414 and the old-peer refusal passed again. The first full forge-wiring run passed 69 and timed out in the unrelated `vcs_live_status_capability_subdir_edits_cli_git_and_auto_fetch_interval` test while waiting for a websocket frame; the complete rerun passed all 70.
