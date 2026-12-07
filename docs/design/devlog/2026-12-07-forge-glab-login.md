# GitLab CLI login

Base: `2a3a51bf2d64bbedf0edc20588aae6251da8bc3b`. Status: WIP, not ready to land.

The resolver tries the existing helper source for glab login and verifies host-bound environment
tokens using an isolated glab account check. The implementation still requires full test and
security review; GitLab CLI login retry and credential precedence coverage are incomplete.

`scripts/disk-preflight.sh`: passed with 1004 GB free. The missing-login test failed before
the resolver change and passed after it. The new environment-token test first failed to compile
because the implementation was absent. `cargo test -p goat2-host-forge` on pre-merge commit
`965cfde2a6a`: 303 passed, 0 failed. The test was run on the same worktree content just before
that commit. `pnpm check:ratchets` began a dependency install and was interrupted; it did not pass.

NOT RUN: full host-forge and forge_wiring suites, clippy, ratchets, final discipline check,
cross-platform verification, independent review. The machine's load exceeded its core count.
