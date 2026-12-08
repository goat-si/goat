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

Initial focused verification: 13 fork tests and the rewrite regression pass. NOT RUN:
final host wiring, clippy and host test-target check pending.
