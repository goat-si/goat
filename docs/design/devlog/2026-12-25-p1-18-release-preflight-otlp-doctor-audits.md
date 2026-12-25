# P1-18: release preflight, required wire budget, host size profile, OTLP export and two doctor audits

## Goal

A release with a wrong tag, channel or input stops within seconds. A pull request that breaks the wire budget cannot
pass PR Fast Gate. The host is built for size on every OS, and its size has a ceiling. A person can send host traces
and metrics to their own collector, off by default and without secrets or prompts. `goat2 doctor prompt-audit` and
`goat2 doctor hook-footprint` say what every agent session pays before its first message.

Class C3, lane W3-L6. Loop: Plan, independent plan audit, Build with failing tests first, Check, independent code
review, Done. The `cxc` command that keeps the loop's state is not installed on this machine, so this entry is the
record of the phases. The optional architect consultation was left out: the lane brief names the sequence above.

## Baseline & Audit Evidence

Baseline `f87a5d84591` (`origin/goat2`, 2026-12-25). Observed by reading unless marked otherwise.

- `.github/workflows/wire-budget.yml` runs as a workflow of its own. `ci.yml:2330` (`ci-pr-gate`, "PR Fast Gate") does
  not wait for it, so a red wire budget leaves the gate green. The comment at `ci.yml:895` is about testkit links and
  only names `wire_budget.rs` as an example. It is no placeholder and stays.
- `goat2-release.yml` `prepare` validates tag, inputs, ancestry, CI and promotion in one 400-line step, stops at the
  first problem, and lets these through: `stage=rc` on nightly (silently built as a normal nightly), a
  `hotfix_override` under 8 characters or on nightly (ignored), and `publish=true` while
  `GOAT2_RELEASES_PUBLISH` is not `true` (hours of builds, then `publish` is skipped). The stable hold is read only
  after the CI and nightly lookups.
- `scripts/build-dev-app.sh:857-860` builds only the macOS `goat2-host` package with `opt-level = "s"`. That was
  measured on 2026-12-17 (384,870,384 to 348,028,448 bytes, startup and `/health` latency unchanged,
  `2026-12-17-macos-release-size.md`). Linux and Windows still build it at `opt-level = 3`.
- Sizes shipped in `goat2-v0.1.0-nightly.20261224.3` (`b27963d2f44f`, listed from its server archives):

| Target | goat2-host | goat2 |
|---|---:|---:|
| macos-arm64 (already `"s"`) | 396,508,272 | 34,162,256 |
| linux-x64 | 482,563,224 | 60,191,200 |
| linux-arm64 | 426,746,192 | 57,561,120 |
| win-x64 | 620,766,720 | 62,656,512 |
| win-arm64 | 490,873,856 | 53,308,416 |

- No OpenTelemetry crate is in `Cargo.lock`. `reqwest`, `uuid` and `tracing-subscriber` are. The only spans in the host
  are five in goat2-host-secrets, so an exporter alone would have almost nothing to send.
- `crates/goat2-host-core/src/core/prompt_budget.json` holds the composed prompt bytes per session profile, pinned by
  `instructions_budget_tests.rs`. goat2-host-cli (layer 5) cannot depend on goat2-host-core (layer 5).
- Facade `crates/goat2-host/src`: 7,845 of 8,000 lines.

## Decisions

Made by the lane unless marked otherwise.

### D1. Wire budget as a called workflow

- `wire-budget.yml` gets `workflow_call` and loses `pull_request`, so a pull request runs it once, from `ci.yml`.
  `push` and `workflow_dispatch` stay. Its concurrency group gets a literal `wire-budget` prefix: in a called workflow
  `github.workflow` is the caller's name, and the same group as the caller would cancel the caller.
- `ci.yml` `changes` gets an output `wire` (the path list the workflow had, fail-open like the others, false on a
  draft without an opt-in label). A new job `wire-budget` calls the workflow when it is true. `ci-pr-gate` needs it,
  and requires `success` (a skip is a failure) when `wire` is true.
- Regression test `scripts/ci-wire-budget-gate.test.ts`, run in Repo Hygiene. It runs the real `detect` and gate scripts taken
  out of `ci.yml`: wire paths, docs only, draft (also with only `ci:rust-full`), fail-open, and a wire budget that failed,
  was cancelled or skipped. It also compares the path list with the workflow's `push.paths`.
- `ci.yml` alone decides which pull requests run it. The called job keeps only its push condition, and the calling job
  asks for `github.event_name == 'pull_request'`, so a direct push runs it once.
- Enforcement record. Tier: CI. Surface: GitHub Actions. Known bypass: a merge without a green gate (no ruleset on
  `goat2` requires "PR Fast Gate" today, read from the rules API), or a `Wire-Budget-Raise:` line. Residual risk: a
  crate outside the path list that changes a frame. Final layer: the maintainer who merges.

### D2. Release input preflight

- `scripts/release/release-input-preflight.sh` (bash, jq and gh only) runs as the first step of `prepare`, after a
  sparse checkout of `scripts/release`. A separate job would add a runner start. It reports every problem at once:
  event, tag or version shape for its channel, a real date in a dated nightly, channel, stage, sha, nightly_tag, publish,
  hotfix_override, the publish variable, the stable hold, and ancestry.
- Ancestry is one compare call, limited to 3 seconds. "Not on goat2" fails. A timeout or API error prints a notice and
  leaves the decision to the existing check in `prepare`, which still fails closed before any builder starts.
- Input text in messages is cut to 80 printable characters, so it cannot write workflow commands.
- Hold, publish variable and `hotfix_override` follow `prepare`: a dry run passes with a hold or without the publish
  variable, "off" and "0" mean no hold, and the override is trimmed before it is counted.
- Tests `scripts/release/release-input-preflight.test.ts` run the script with a fake `gh`: each refusal, several at
  once, the slow and failing API, the time limit, and that its patterns equal those in `prepare`.

### D3. Host size profile and ratchet

- `[profile.release.package.goat2-host] opt-level = "s"`, `strip = "symbols"` in the root `Cargo.toml`. Every release
  leg takes it without a command change. Dev and test profiles are untouched. The dependencies (search, embeddings,
  parsers, crypto) keep `opt-level = 3`. A named profile would move the output folder every packager reads.
- `scripts/release/host-size-budget.json` holds a ceiling per target for `goat2-host` and `goat2`.
  `host-size.ts check` compares built binaries with it, `--tighten` lowers it to the measurement plus 3%, and
  `host-size.ts diff` (Repo Hygiene) refuses a raised or removed ceiling without `Host-Size-Raise: <target>/<binary>: <reason>`
  in a commit message or the pull request text.
- The release legs run `check`. Nightly fails over a ceiling. Stable only reports: it builds a commit a nightly already
  passed, with another LTO mode.
- First ceilings are the shipped sizes above plus 3%. macOS already ships the size build, so it needs that room for new
  code. They are tightened from the first nightly that has the profile.
- A dispatched stable release builds an older commit with today's workflow, so the step runs only when the checked-out
  commit has `host-size.ts`.
- A package's `strip` wins over `CARGO_PROFILE_RELEASE_STRIP`, so the comment that documents a symbolized build names the
  package key. The flags in `build-dev-app.sh` stay: they equal the profile and a test asserts them.

### D4. OTLP/HTTP export (goat2-host-diagnostics `otlp`)

- Off unless `GOAT2_OTLP_ENDPOINT` is set. The general `OTEL_*` variables are ignored, because a shell often has them
  for other programs. `GOAT2_OTLP_HEADERS` (`name=value,...`, percent-encoded) carries collector credentials. Both are
  taken out of the process environment after `service.env` is applied and before the login shell or any thread starts, and join `HOST_RUNTIME_ENV_KEYS`, so no agent sees them.
- The endpoint is https, or http on a loopback address. No user info, query or fragment. Redirects are not followed.
  A bad value turns export off with one warning that does not repeat the value. A loopback collector is reached without
  a proxy.
- JSON encoding of OTLP 1.x to `/v1/traces` and `/v1/metrics`, with `reqwest`, no new external crate.
- Redaction is an allowlist. Span and metric names are compile-time strings. An attribute leaves only if its key is on
  the list and its value has the type and shape the list gives. Event messages, thread ids, paths, tool names, server
  names and all other fields are dropped and counted in `droppedAttributesCount`. There is no switch to send content.
- Spans: every `goat2*` span at info or above, and one per HTTP request (method, route template, status) from a
  middleware that is added only when export is on, on the main router and on the agents' own listener, so MCP calls are
  covered. An unknown method reads `_OTHER` and a request without a route `unmatched`.
- The enabled subscriber is a second stack: `GOAT2_LOG` filters the stderr and `host.jsonl` layers, and the export layer has
  its own filter, because the default `warn` would otherwise turn every span off.
- Metrics every 60 seconds: uptime, resident memory, log events by severity, MCP tool calls by transport (counters
  in goat2-host-diagnostics that only rise), spans dropped.
- Bounded: 2,048 queued spans, 32 attributes and 16 events per span, 10-second requests, three tries for 429, 502, 503
  and 504, two seconds to flush at shutdown.
- When off: no layer, client, task, timer or middleware. The subscriber is built by the function used today.
- Wiring outside the listed crates, needed so the feature is reachable: `crates/goat2-host/src/{main,logging,server}.rs`
  (about 60 lines, under the cap) and two names in `goat2-engine-api` `HOST_RUNTIME_ENV_KEYS` (AGENTS.md rule).
  `goat2-host-core/src` is not touched.

### D5. `goat2 doctor prompt-audit` and `goat2 doctor hook-footprint`

- Pure logic in goat2-host-diagnostics `doctor/{prompt_audit,hook_footprint}.rs`, reading and rendering in
  goat2-host-cli `domains/doctor_audits.rs`. Both take `--cwd <path>` (default: the current folder), work without a
  running host and change nothing. JSON is the doctor's report (`version`, `dataDir`, `health`, `checks`) plus `prompt`
  or `hooks`. `Area` gets `Prompt` and `Hooks` (consumers: `Area::ALL`, `title`, `Report::render`).
- prompt-audit: GOAT's prompt and tool list per session profile (from `prompt_budget.json`, compiled in), the global and
  workspace instruction files a Codex, Claude or Antigravity session loads, the enabled skills' listed names and
  descriptions by source, and a total per provider. Token numbers are bytes / 4 and labelled as an estimate. It prints
  sizes and paths, never file content.
- hook-footprint: hooks from the Claude, Codex, Cursor and Gemini config files (user, workspace, managed, enabled
  plugins), by event, with disabled ones apart. It never runs a hook. For session-start hooks it starts each interpreter
  of a fixed list (node, python3, bash and the like) once with `--version`, found on PATH, never by a relative path or
  inside the workspace, from the temporary folder with the doctor's scrubbed environment and time limit. That time is
  the least a start costs. It shows a hook's program name only, never its arguments
  or environment.
- Warnings: an instruction file or chain over 32 KiB, a config file that cannot be read, a start hook whose program is missing, a
  start hook run through a package runner, and more than 500 ms of interpreter starts.

### Plan audit

Independent review by Claude Opus 5.6 (high), read only, 2026-12-25: GO-WITH-FIXES, six P1, nine P2, six P3. All six P1 are
folded in above: headroom of the first ceilings, older commits without the size script, the enabled subscriber's filters,
the agents' listener, interpreters inside a workspace, and drafts with only `ci:rust-full`. The P2 and P3 findings are folded
in too, with one exception: `scripts/ci-pr-gate.sh` and `scripts/test-ci-pr-gate.sh` are unused leftovers of an older gate
and stay for a cleanup of their own.

### Code review

Independent review by Claude Opus 5.6 (high), read only.

| Round | Commit | Result |
|---|---|---|
| 1 | `99fc2a3e59` | two P1, eight P2, five P3 |
| 2 | `43a95da58b` | one P1 (the first one of round 1 was only partly fixed), one P2, two P3 |
| Confirmation of that fix | `1b427bd177` | GO, zero P0, zero P1, one P2, two P3 |

- P1, round 1 and 2: hook-footprint could show a part of a hook's argument as its program. The parser refused the shell
  signs it knew. It now names a program only when every sign of the word is one a path can have.
- P1, round 1: hook-footprint could start an interpreter of the project when it ran in a subfolder. The outermost
  repository is now refused, and is not on the PATH of what the doctor starts.
- The P2 and P3 findings are fixed or listed under Open Gaps. The commit after `1b427bd177` (`b9ce503c82`) holds the
  fixes of the confirmation's findings. No independent reviewer has read it, or the merge of `goat2` after it.

## Order of work

1. D1 and D2, then D3 (workflow and scripts, no Rust dependency).
2. D4 pure parts (config, redaction, encoding), then layer and worker, then facade wiring.
3. D5 pure parts, then the CLI.
4. `IMPLICIT_REVERSE_DEPS` gets goat2-host-core to goat2-host-cli for the compiled-in `prompt_budget.json`.
5. Docs: `docs/RELEASE.md`, `docs/operations/otlp-telemetry.md`, `docs/structure/{40_deps,41_host_crates}.md` where they
   name these parts, this entry.

## Verifiers

| Command | Reads |
|---|---|
| `node --test scripts/ci-wire-budget-gate.test.ts scripts/goat2-release.test.ts scripts/check-ci-cache-policy.test.ts` | `ci.yml`, `wire-budget.yml` |
| `node --test scripts/release/release-input-preflight.test.ts scripts/release/host-size.test.ts scripts/release/signpath-workflows.test.ts scripts/release/promotion-ladder.test.ts` | the new scripts and release workflows |
| actionlint 1.7.11 (the version and hash of `workflow-lint.yml`), `scripts/check-workflow-pins.py` | `.github/workflows` |
| `cargo test -p goat2-host-diagnostics -p goat2-host-cli --locked`, `cargo test -p goat2-host --lib logging` | the Rust changes |
| `cargo clippy ... --all-targets -- -D warnings`, `cargo fmt --check` | the same crates |
| `pnpm check:ratchets`, `pnpm check:parity`, `node scripts/check-discipline.ts origin/goat2 HEAD` | the whole diff |
| `goat2-host` started on a scratch data folder with a local collector, and again without the variable | the wired export |

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `goat2_w3-l6-release-preflight-otlp-doctor` | W3-L6 | all of the above | see the pull request |

## Verification Proofs

Linux x64, rustc of `rust-toolchain.toml`, Node 26.12.1. `26ec9a2ffb` is the merge of `origin/goat2` at `2ac96e347e` into
the lane. Only this entry changed after it.

| Check | Result on `26ec9a2ffb` |
|---|---|
| `cargo test -p goat2-host-diagnostics -p goat2-host-cli --locked` | 193 and 174 passed |
| `cargo clippy -p goat2-host-diagnostics -p goat2-host-cli -p goat2-host --all-targets --no-deps --locked -- -D warnings` | pass |
| `cargo test -p goat2-host --locked --test otlp_export` (real host process, export on and off, both listeners) | 4 passed |
| `cargo test -p goat2-host --locked --lib logging` | 3 passed |
| Wire gate, release, preflight, size, promotion and cache policy script tests | 65 passed |
| `scripts/ci-select-rust-crates.test.py`, `scripts/check-layers.py` | 42 passed, 0 violations |
| actionlint 1.7.11 on the changed workflows, `scripts/check-workflow-pins.py` | pass |
| `node scripts/check-ratchets.ts` | exit 0, no cap changed. `crates/goat2-host/src` has 7,958 of 8,000 lines |
| `node scripts/check-surface-parity.ts` | 0 findings |
| `node scripts/check-discipline.ts origin/goat2 HEAD`, `cargo fmt --all --check` | 0 findings, pass |

- Failing test first for the round 2 P1: `A=$[ 7 ] node` showed `7` before `1b427bd177` and shows nothing since.
- Both doctor commands ran from the built `goat2` on a scratch home, as text and JSON. The hooks held a marker secret, a
  command that writes a file, and a `python3` planted in the repository first on PATH. The secret was in no output, no
  hook ran and the planted program did not start.
- Preflight against the real GitHub API, five runs with a valid nightly tag: 0.44 to 0.65 seconds.
- `goat2-host-core/src`: no change. `rmcp`: no change.
- Host links used `CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=gcc`, because clang finds no libstdc++ on that machine.

NOT RUN:

- A release build with the new profile. The attempt on Linux ran out of memory. The size on Linux and Windows is therefore
  unknown, and the first nightly will show it. Only the macOS gain is measured (2026-12-17).
- Startup and `/health` times of a Linux or Windows host built for size.
- Any GitHub workflow run, so neither the called wire budget nor the preflight has run on a runner.
- `scripts/release/signpath-workflows.test.ts` passes only with a default Rust toolchain, which that machine lacks. It
  fails the same way on the base.
- Windows and macOS runs of the Rust tests and of the two doctor commands.
- The hook file formats against current releases of the four agent CLIs.
- `cargo test --workspace`.

## Open Gaps

1. No ruleset on `goat2` requires PR Fast Gate, so the gate still depends on the maintainer who merges.
2. After the first nightly, lower the size ceilings with `host-size.ts check --tighten`. Until then they sit 3% above the
   sizes shipped without the profile and catch growth only beyond that.
3. hook-footprint: a project without `.git` is known only by the folder the command runs in. A link the person made in a
   trusted folder to a program of the project still counts as trusted.
4. The export has no logs signal and no protobuf bodies.
