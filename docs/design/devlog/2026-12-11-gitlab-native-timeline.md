# GitLab native timeline

## Goal and baseline

Port the GitLab helper's activity reads to the native forge provider. Baseline: `092aa376f21a6dd7f7948e4b9620966ccc57c0c9`.

## Decisions

The port follows `packages/v1/source-control-gitlab/src/server/GitLabPullRequestProvider.ts` and its CLI decoders. Five reads run concurrently; ordinary command failures, including the helper's recorded HTTP 401, fall back, while rate limits and dispatch-fence errors propagate. Permission probes are private to this lane until the checks implementation is integrated.

## Verification

The contract recorder produced 17 synthetic timeline scenarios twice with identical fixture bytes. A focused replay passed; the latest GitLab suite on the working tree passed the timeline and scoped-commit tests (33 passed) but failed `backend_tests::an_invalidated_fence_sends_nothing` and `backend_tests::a_summary_read_through_forge_service_matches_the_helper`. An earlier run also failed `diff_tests::diff_and_contents_contracts` (`contents-binary`), which passed on the latest run.

NOT RUN: whole-workspace tests and cross-platform checks. This lane did not push or merge.
