# GitHub workflow dispatch (GH-27)

Initial base `d5c2eec39a4b0828a91abc107efc15af71a4fbec`; rebased on `ac7deec63830ce2b9c656ae5b913f0ae30f4ddb7` after GH-37 landed. GH-37 review fixes were completed first and pushed at `bd09baf3464778dd3ae7c2e2b76fe055e940428f`.

The helper reads at most 30 repository workflows and their YAML files at the exact PR head SHA, with 64 KiB per file and a 120 KiB aggregate definition budget. YAML aliases are not expanded; duplicate keys and malformed fields fail closed. `workflow_dispatch` inputs support string, boolean, choice, number and environment, with at most 10 inputs. Dispatch re-reads the PR, requires its head repository to match the target, verifies the branch reference still has the admitted SHA, re-reads the chosen workflow schema, validates values and issues one non-replayed POST. The host obtains fresh provider and viewer capabilities and checks the head before dispatch. An ambiguous POST remains an unknown outcome.

Workflow definitions are returned only on an explicit optional `includeWorkflows` request through the existing workflow read frame; old clients do not receive the extra response field, and new clients request it only after the host advertises `dispatch-workflow`. The UI loads definitions on demand, confirms before sending and refreshes runs after success. All nine locales include new strings.

The parser/dispatch action tests failed first for absent implementation; host action permission and browser form tests also failed first. A panel-level test failed when its action was deliberately disabled and passed with the actual implementation. Fake transport tests cover exact-head YAML reads, successful dispatch, fork and invalid input refusals, and one ambiguous POST. A demo screenshot of the form was captured in scratch.

The full helper suite passed 185 + 239 tests after updating the escaped-path fixture to make the new YAML dependency available. The forge host suite passed 407 tests with four test threads; no `.dSYM` bundles were found. The demo screenshot is `gh27-workflow.png` in the forge scratch directory.

NOT RUN: remaining final browser, host and workspace gates; live GitHub writes; independent review.
