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

Review follow-up: empty `insteadOf` and `pushInsteadOf` prefixes now match and refuse a
second rewrite. The guard reads complete raw Git output and fails closed on incomplete or
malformed configuration. Real Git tests cover both empty prefixes, another rewrite, and a
successful local pinned push in the presence of a different configured push URL.

Pinned pushes resolve a single tracking destination from the configured fetch refspec,
respect negative refspecs and skip ambiguous or absent mappings. They snapshot that ref
before pushing and update it with compare-and-swap; a concurrent change leaves the ref
untouched and reports the completed push. The unrelated hardcoded pre-push refresh is
skipped for pinned pushes. A successful pinned push permits PR creation even when a
fetch refspec intentionally excludes that branch. Real Git and fork fixture tests cover
custom and excluded mappings and the concurrent tracking update. Five pinned-URL tests
and 16 fork tests passed on macOS. NOT RUN: Git 2.43 / Linux verification.

Final follow-up checks: `cargo test -p goat2-host-forge --lib` passed 453 tests; the five pinned-URL tests, including real Git cases, and 16 focused fork tests passed. Strict host-forge Clippy,
`cargo check -p goat2-host-core -p goat2-host --tests`, formatting and ratchets passed.
All four host-swap wiring tests and the fork-create wiring test passed. The full
`forge_wiring` suite had 80 passes and one failure: the known baseline
`vcs_live_status_capability_subdir_edits_cli_git_and_auto_fetch_interval` timed out waiting
for a websocket frame on this Mac. NOT RUN: Git 2.43 / Linux; coordinator verification
on lidge remains necessary.
