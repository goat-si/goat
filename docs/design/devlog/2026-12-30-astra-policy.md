# Repository gates and Train 8 reuse

## Scope and evidence

The diff checker in #7884 at `2774db1ed3` used branch names and commit titles for budget relief.
The gate in `.github/workflows/ci.yml` at `bbc8bb6a7f` allowed native-only changes to skip the TypeScript
job that ran ratchets. GOAT 1 at `bd37d35b33`, `.github/workflows/goat-ci.yml:122`, plans check and test
jobs but has no equivalent repository budgets.

## Decisions

Judge each ready PR on the exact synthetic merge. Run the base scripts and parser independently of the
candidate policy, then run the head checks. Verify a train's PRs, heads and gates and reproduce the
combined tree for aggregate size relief. Compare per-file AST findings to the same base and count Rust
test bodies separately from production. Preserve the four measured ceilings until the next cleanup.

| Tree | Dedicated test files | Test lines including inline Rust | Files over 1,000 | Comment lines |
|---|---:|---:|---:|---:|
| Initial audit, `bbc8bb6a7f` | 9,081 | 3,177,719 | 364 | 414,282 |
| Last pre-policy train, `1ad71be510` | 9,101 | 3,184,754 | 365 | 415,041 |

The coordinator approved the second measurement when Train 8 landed during verification. Its desktop
follow-ups `9f28e760a8` → `91ba676ebd` → `226d210f6b` preserved the Rust, Windows, wire and selected
web-unit inputs. Require a successful proof for every Fast matrix member and rerun the desktop build.

## Checks

The base and head runner passed against `bbc8bb6a7f` at `6e06499492` after including the lockfile patches,
lift manifest and compiler configuration. The first workspace typecheck caught a stale web fixture inventory.
Deriving it from the registry passed all nine web ratchet tests. A new regression rejected a successful
proof with no PR association only after the resolver began requiring the matching PR and base branch.
The landing harness passed 167 assertions. Exact delivery checks and independent verdicts accompany the bundle.

NOT RUN: hosted workflows, app builds and release jobs. The work changes repository policy and tests only.
