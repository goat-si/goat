# GitHub workflow dispatch (GH-27)

Initial base `d5c2eec39a4b0828a91abc107efc15af71a4fbec`; rebased on `71ff7ddfb228644795684d1cfe9aed82e4c6ac11` after GH-37, GH-22 and GH-26 landed. GH-37 review fixes were completed first and pushed at `bd09baf3464778dd3ae7c2e2b76fe055e940428f`.

The helper reads at most 30 repository workflows and their YAML files at the exact PR head SHA, with 64 KiB per file and a 120 KiB aggregate definition budget. YAML aliases are not expanded; duplicate keys and malformed fields fail closed. `workflow_dispatch` inputs support string, boolean, choice, number and environment, with at most 10 inputs. Dispatch re-reads the PR, requires its head repository to match the target, verifies the branch reference still has the admitted SHA, re-reads the chosen workflow schema, validates values and issues one non-replayed POST. The host obtains fresh provider and viewer capabilities and checks the head before dispatch. An ambiguous POST remains an unknown outcome.

Workflow definitions are returned only on an explicit optional `includeWorkflows` request through the existing workflow read frame; old clients do not receive the extra response field, and new clients request it only after the host advertises `dispatch-workflow`. The UI loads definitions on demand, confirms before sending and refreshes runs after success. All nine locales include new strings.

The parser/dispatch action tests failed first for absent implementation; host action permission and browser form tests also failed first. A panel-level test failed when its action was deliberately disabled and passed with the actual implementation. Fake transport tests cover exact-head YAML reads, successful dispatch, fork and invalid input refusals, and one ambiguous POST. A demo screenshot of the form was captured in scratch.

On integrated code head `947b506386d8a753b8456ffedace79b12e796a11`, helper tests passed 186 + 250, workspace typecheck, ratchets, v1-lift, fakeHost (29), browser (93), contract bless (6), contract fixtures (11), roundtrip (44), forge host tests (410), formatting and clippy passed. The first helper run had a GitLab fake-child startup timeout while contract tests ran; the full suite passed on rerun without competing gates. The isolated packaged helper smoke passed after updating its dependency fixture for ESM export maps and nested package versions; it ran on Node 26. The demo screenshot `gh27-workflow.png` was recaptured and inspected on the integrated code.

The integrated `cargo check -p goat2-host-core -p goat2-host --tests` and forge wiring suite (70 tests) passed. The helper's additional `check:v1` reports three manifest/tsconfig drift errors already present on the integration base; `v1-lift --check` passed.

NOT RUN: Node 22 bundle smoke; live GitHub writes; independent follow-up review.

## GH-27 review follow-up

The malformed-sibling and deeply nested YAML regressions failed before the fix. Parsing now catches parser exceptions and checks an iterative AST depth limit of 32 and node limit of 4,096 before conversion. A file with invalid, unsupported, aliased or oversized content is omitted and sets the existing incomplete-list indicator; provider transport, authentication and rate-limit failures still propagate. A valid workflow can still be dispatched when a sibling file is invalid. Tests cover deep flow and block nesting, node count, invalid siblings, transport errors, and the panel's omission notice.

On review code head `bd3914493e1ed474a67a257beb4e8177c1214364`, helper suite (189 + 251), helper and workspace typecheck, ratchets, v1-lift, fakeHost (29), focused browser (94), and Node 26 bundle smoke passed. The previously started integrated forge wiring suite also passed all 70 tests. Contract and Rust code did not change in this follow-up.

NOT RUN: Node 22 bundle smoke; live GitHub writes; independent follow-up review.
