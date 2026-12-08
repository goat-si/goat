# Fork PR push compatibility

Git 2.43 treats an empty `remote.<name>.pushurl` entry as a real destination. The previous
fork push supplied an empty entry before the verified URL and failed with `fatal: no path
specified`; Git on the development Mac accepted it. A failing-first fake Git regression
rejected the empty entry and reproduced the push failure.

The fork path pushes the pinned URL with an explicit commit-to-branch refspec, rechecks
remote identities and refuses a second URL rewrite, then updates the matching remote-tracking
ref and records upstream on the named remote. HTTP URL credentials are refused to avoid
placing them in process arguments; a credential helper can supply them instead. Fixture Git
wrappers isolate HOME, XDG and Git global/system configuration, and initialize main and an
identity explicitly. The fixture-only GitHub-to-local URL rewrite is hidden from the rewrite
check by the fake wrapper; a separate real-Git test verifies rewrite rejection.

Verification on macOS: 13 focused fork tests, two pinned URL safety tests, four host-swap
wiring tests and the fork-create wiring test passed. `cargo check -p goat2-host-core -p
goat2-host --tests` and strict Clippy for host and host-forge passed before the final URL
credential guard; host-forge strict Clippy and fork tests passed again afterward.
NOT RUN: Git 2.43 / Linux verification; the coordinator will run it on lidge.
