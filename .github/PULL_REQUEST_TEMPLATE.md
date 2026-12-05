## Summary

- Explain the user-visible or maintainer-facing change and why it is needed.
- **WIP / Draft PRs:** open work-in-progress PRs (including contributor fork PRs) as **Draft** to skip expensive Rust/TS compiles while iterating; mark **Ready for review** to run fast scoped checks (`Repo Hygiene`, `Fast TypeScript checks`, changed-crate `Fast Rust check`). Both owner and contributor PRs run fast-only on PR and batch-squash into `goat2` (maintainers can add `ci:run`, `ci:rust-test`, `ci:rust-full`, `ci:web`, `ci:mobile`, `ci:pen`, or `ci:full` for selective slices).
- If this PR carries, rebases, supersedes, or reimplements another author's PR, reference it (e.g. `Carries #<number>` / `Supersedes #<number>`) and include an account-linked `Co-authored-by: <Name> <<id>+<login>@users.noreply.github.com>` trailer in both your branch commit and this description so contributor credit survives squash merge.

## Verification

- List the exact commands you ran (for example `cargo fmt --check`, `cargo check --workspace --all-targets --locked`, `cargo test --locked -p <crate>`, `python3 scripts/check-layers.py --manifests`, `pnpm -r typecheck`, `pnpm check:ratchets`) and their results.
- Name any checks deliberately not run and why. Never describe an unrun suite as passing.
- If this PR changes the UI (`apps/web/`, `apps/desktop/`, `apps/mobile/`), drag a screenshot of the change into this description (do not commit screenshots to the branch).

## Checklist

- [ ] Scope stays focused and avoids unrelated cleanup.
- [ ] Focused regression tests were added or updated for behavior changes.
- [ ] Docs or provenance notes were updated when needed.
- [ ] Security-sensitive changes (auth, secrets, sandbox/permissions, Pen 2, workflows, release) were explicitly reviewed and preserve GOAT 2's `full-access` default unless an owner decision states otherwise.
- [ ] Contributor attribution (`Co-authored-by:` with GitHub-linked email) is preserved if carrying another author's work.
