# PR deployments and environment reviews

## Goal and baseline
GH-28 reads GitHub deployments for the current PR head and allows authorized reviewers to approve or reject waiting deployments. Started from `ac7deec63830ce2b9c656ae5b913f0ae30f4ddb7` on `goat2`.

## Decisions
The new `pull_request_deployments` panel method is separate from the existing workflow-run response, so older peers can refuse it without accepting an unfamiliar response shape. The helper bounds deployments, waiting runs, pending environments and status reads, and returns the observed head for the panel to compare against the displayed PR head. Environment links are HTTPS only. Review actions require a fresh host capability and expected head, and the helper re-reads the run and pending environments before a single non-replayed POST. A lost or malformed POST response is an unknown outcome.

## Verification in progress
The helper regression first failed because the driver did not exist; the host admission test first failed on the unsupported action; the browser regression first failed because the panel did not exist. The helper unit and adapter tests subsequently passed, the three focused host tests passed, and the browser panel tests passed. The demo Playwright run exercised approval after confirmation and captured `gh28-deployments.png` and `gh28-confirm.png` in lane scratch. Vite logged an existing ResizeObserver loop warning and repeated demo PR key warnings during that run.

NOT RUN: final rebased gate suite, cross-platform host checks and workspace-wide tests.
