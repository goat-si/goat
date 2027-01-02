# Issue and PR labels

Two workflows label new issues and pull requests on `goat-si/goat` with fixed rules, ported from the
`lidge-jun/opencodex` PR labeler. No model reads the text, and nothing in an issue or PR can choose a label outside
the taxonomy in `.github/scripts/triage-labels.cjs`.

| Workflow | Trigger | What it sets |
|---|---|---|
| `issue-triage.yml` | issue opened, edited or reopened | type, area, OS and a priority hint |
| `pr-labeler.yml` | `pull_request_target` (opened, edited, synchronize, reopened, ready, labeled, unlabeled) | type, area and OS |
| `triage-rules.yml` | PRs that change the rules | runs the unit tests in `.github/scripts/*triage*.test.cjs`, `pr-labeler.test.cjs` and `pr-evidence.test.cjs` (`pr-evidence.yml` runs the default branch's rules through `pull_request_target`) |

## Taxonomy

| Group | Labels | Set by |
|---|---|---|
| Type (one per item) | `bug`, `enhancement`, `documentation`, `chore`, `ux` | workflows and maintainers |
| Maintainer-only | `duplicate`, `invalid`, `wontfix`, `needs-info`, `roadmap`, `upstream-tracking` | maintainers |
| Priority | `priority: P0` to `priority: P3` | issue workflow (hint) and maintainers |
| Area | `area:web`, `area:desktop`, `area:mobile`, `area:host`, `area:pen`, `area:goat-bot`, `area:remote`, `area:providers`, `area:cua`, `area:phone-use`, `area:fleet`, `area:mcp`, `area:memory`, `area:release`, `area:marketing`, `area:ci` | workflows and maintainers |
| OS | `os:macos`, `os:linux`, `os:windows`, `os:ios`, `os:android` | workflows and maintainers |

`area:server` (GOAT 1 server) stays for old issues and is never set automatically. Area labels keep the repository's
existing `area:<name>` spelling, so the taxonomy adds no second spelling of a label that already exists. The
workflows create a taxonomy label only when it is missing and never edit or delete an existing label.

## How each label is chosen

- **Type of a PR.** The conventional-commit prefix of the title (`fix:` is `bug`, `feat:` and `perf:` are
  `enhancement`, `docs:` is `documentation`, `chore:`, `refactor:`, `test:`, `ci:`, `build:` and
  `revert:` are `chore`, `ux:` is `ux`), then a GOAT-style `scope: verb` title (`mobile: fix ...`), then a
  leading verb (`Fix`, `Add`, `Document`). A title that says nothing falls back to the commit subjects, where
  `chore` and `documentation` only support another type and a real mix such as `fix` plus `feat` stays
  unlabeled. A PR that changes only docs and Markdown is `documentation`.
- **Type of an issue.** Title tags (`[Bug]`, `[Feature]`, `[UX]`, `[Docs]`, `[E2E-*]` is a bug report), then the
  same prefix and verb rules, then a short list of words (`fails`, `crash`, `never`, `wrong` and similar is
  `bug`, `add`, `allow`, `option to` is `enhancement`). Quoted text and code spans are ignored, so a quoted error
  message or UI string does not pick labels.
- **Area.** For PRs, from changed paths (most specific rule first, so `crates/goat2-host-cua/` is `area:cua`
  and other `crates/goat2-host*` folders are `area:host`) and from the title scope (`feat(host,web): ...`).
  Lockfiles and manifests (`package.json`, `Cargo.lock`, ...) give no area, so a dependency bump
  carries only its type. For issues, from title words and tags.
- **OS.** For PRs, from platform path segments (`windows`, `mac`, `linux`, `ios`, `android`, `.ps1`,
  `.service`). For issues, from title words such as `Windows`, `macOS`, `Ubuntu`, `iPhone` and `APK`.
- **Priority (issues only).** `priority: P0` only for credential exposure, data loss, auth bypass or remote code
  execution named in the title. A declared `Severity ... P1` line near the top of the body is used as written, except
  that a declared P0 without that evidence becomes P1. A bug title with `crash`, `hangs`, `fails on all`,
  `regression` or `cannot start` gets `priority: P1`. Everything else is left to a maintainer.

## People win

- Once anyone other than `github-actions[bot]` adds or removes a label of a group (type, priority, area or OS) on an
  item, the workflows leave that group alone on that item for good. An event without an actor counts as a person's.
- On issues the workflow only adds labels. An existing type or priority is never replaced.
- On PRs the type follows the title, but a type label is only replaced when the bot itself added it. Area and OS
  labels are only added.
- Each run re-reads labels and events right before it writes, adds the new type before removing the old one, and
  writes all additions in one call.

## Label events and CI

`ci.yml` (which calls `wire-budget.yml`), `client-packages.yml`, `formal-verify.yml` and `pr-evidence.yml` listen to
`labeled` and `unlabeled` (`native-ios.yml`, `native-android.yml` and `workflow-lint.yml` to `labeled` only) so that
`ci:*` opt-ins and `ui-screenshot-waived` take effect, and a new run in a PR's concurrency group cancels the running
one. Label changes made by the workflows use `GITHUB_TOKEN`, which by GitHub's rules starts no other workflow run, so
the labeler never restarts CI. A label that a person or a personal token adds to an open PR (including
`triage-backfill.cjs`) does restart that PR's CI run once. A run for an unrelated label cannot simply be moved to its
own concurrency group, because its skipped jobs would still post a `PR Fast Gate` result on the same head commit
before the real run finishes.

## Backfill and maintenance

```bash
node .github/scripts/triage-backfill.cjs --repo goat-si/goat              # dry run: prints the plan
node .github/scripts/triage-backfill.cjs --repo goat-si/goat --apply      # creates missing labels, applies the plan
node .github/scripts/triage-backfill.cjs --repo goat-si/goat --number 6312 --apply
```

It runs the same `runIssueTriage` and `runPrLabeler` code as the workflows through `gh api`. Labels it applies come
from your account, so the workflows treat those groups as set by a person afterwards. Apply it to PRs while their CI
is idle. A rule change goes into `triage-labels.cjs` with a test in the matching `*.test.cjs` file. The live
workflows run the default branch's copy, so a change takes effect when it lands on `goat2`.
