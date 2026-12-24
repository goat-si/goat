# Dependabot rollup, 2026-12-24

## Goal
One reviewed pull request that carries the five open Dependabot pull requests on `goat2` (#7152, #7127, #7126, #7125,
#7124), so they can be closed together. Every bump was checked. Five updates are held back, for the reasons under
Decisions.

## Baseline & Audit Evidence
Baseline `b27963d2f4` (2026-12-24). Observed:

- Actions: every new pin with a version tag equals the commit of that tag (`gh api repos/<owner>/<repo>/commits/<tag>`),
  and GitHub reports each commit signature as verified. `dtolnay/rust-toolchain` is pinned to its `master` branch. The new
  pin is the tip of 2026-12-10, one commit ahead of the old pin, and that commit only edits `scripts/update-revs.sh`.
  Dependabot left the old date in the comment, corrected here.
- The new action majors run on Node 24 and need Actions Runner 2.327.1. Recent job logs show 2.339.1 on the eight Linux
  runners and 2.338.2 on the macOS runner.
- Breaking changes in the accepted action majors compared with our use: no `require('@actions/github')`
  or own `getOctokit` in `github-script` steps, no HTTP proxy, and both `pull_request_target` workflows check out the
  default branch, which `checkout` 7 still allows. `setup-node` caches automatically for npm only, so pnpm jobs keep their
  explicit `cache` input. `create-github-app-token` 3 still accepts `app-id` and prints a deprecation warning.
- npm: all 56 added lockfile entries carry the registry's sha512. None has an install script. The youngest release was
  8.0 days old, so all are past the 7-day cooldown. `pnpm audit` reports the same advisories before and after.
- Cargo and Go: the crate checksums match the published archives, and the Go sum matches sum.golang.org. The source
  diffs of `tar`, `tracing-attributes` and `ws` were read.

## Decisions
- **Held back: `actions/download-artifact` 4.3.0 -> 8.0.2** (#7126, found by the independent review). From version 5, a
  `pattern` that matches exactly one artifact extracts into `path` itself, without a folder named after the artifact.
  The Linux arm64 leg of `goat2-release.yml` matches one artifact and its unpack step requires that folder, so the
  release would stop there. `upload-artifact` 7 still writes a zip by default, which 4.3.0 extracts.
- **Held back: `pnpm/action-setup` 4.3.0 -> 6.1.1** (#7126). Version 6 runs `npm ci` with the `npm` on `PATH`. Several jobs,
  the Linux x64 release leg among them, run this action on self-hosted runners before `setup-node`, and it is not proven
  that those runners have a system `npm`.
- **Held back: `@transcribe-cpp/*` 0.4.1 -> 0.6.0** (five packages, #7152). The 0.6.0 package declares C header hash
  `bbf5386cbd965136`. `crates/goat2-host-speech/src/speech/worker/native.rs` and `scripts/stage-speech-engine.sh` accept
  only 0.4.1 with `f99ad4169374b8f3`, and the struct layouts in `native.rs` are those of the 0.4.1 header. The bump needs
  an engine port.
- **Held back: `oxc-transform-react` 0.152.0 -> 0.163.0** (#7125). The newer React Compiler skips `ConversationTimeline`
  (`MessagesTimeline.tsx`) and `usePullRequestRefreshRevision` (`pullRequests.ts`), so `react-compiler-bailouts` goes from
  0 to 2. With 0.152.0 it is 0 again.
- **Held back: `jsdom` 31.0.1 -> 31.3.0** (#7152). It alone makes two web unit tests fail, one in
  `V1PullRequestsScreen.test.tsx` and one in `sideChatFileLink.test.tsx`. Both pass on the baseline, and they failed again
  with only `jsdom` changed. The cause inside `jsdom` was not traced. Its indirect updates stay out as well.
- The lockfile was resolved from the baseline. The lockfile in #7152 is older and would move `@tiptap/*` from 3.35.3
  back to 3.35.2.
- `@pierre/highlights` 0.7.0 changes only the catalog entry. No workspace package uses that entry, and the native lexers
  stay generated from 0.2.0.

## Active Branches/SHAs
| Branch | Scope | Base |
|---|---|---|
| `chore/deps-rollup-2026-12-24` | this rollup | `b27963d2f4` |

## Verification Proofs
Observed on this branch, on Linux x64. JavaScript suites ran on Node 26.12.1.

- `pnpm typecheck`, `pnpm check:ratchets`, `pnpm check:i18n`, `pnpm lint:oxlint`, and
  `node scripts/check-discipline.ts origin/goat2 HEAD` -> exit 0.
- `node apps/web/scripts/check-entry-bundle.mjs` -> passed. Entry JS 1,387,161 -> 1,380,417 B gzip, and every start state
  is 17,012 to 21,137 B gzip smaller.
- Unit suites -> client 3,990, shared 1,730, contracts 1,116, pen-protocol 466 passed. motion, features, oxlint-plugin,
  chrome-extension, agent-cursor, channels-bridge, secret-redaction, usage-model and bot-face passed.
- `vitest --project browser` on the Office preview, i18n and wizard popup files -> 12 passed.
- `pnpm --filter @goat2/desktop build` and `pnpm --filter @goat2/chrome-extension build` -> exit 0.
- `cargo check --workspace --locked` -> exit 0. `cargo test --locked` on goat2-engine-acp, goat2-repo-map,
  goat2-host-diagnostics, goat2-host-core, goat2-host-speech, goat2-host-forge and goat2-host-mcp-dispatch -> 3,959 passed,
  0 failed, 6 ignored.
- In `pen/`: `go vet ./...`, `go mod verify`, `go mod tidy -diff` and `go test ./...` -> exit 0.
- `python3 scripts/check-workflow-pins.py` and actionlint 1.7.11 -> no findings.
- Failing before and after this change, on the same machine: one `browser-core` test (expects 15 page scripts, the tree
  has 16), three desktop `compileCache.test.ts` tests, and one `signpath-workflows.test.ts` test (this machine has no
  `cargo-xwin`).
- `pnpm --filter @goat2/web test` -> 1,528 files, 11,169 passed, 3 skipped, 0 failed.
- Independent review, round 1: one P1 (`download-artifact` 8) and one P2 (`pnpm/action-setup` 6). Both updates are now
  held back. Round 2: no P0, P1 or P2. Its P3 (typecheck older than the last dependency change) is closed by a rerun.
  `jsdom` was moved back after round 2, and that step had no separate review.
- NOT RUN: the changed workflows on GitHub runners, macOS and Windows builds, `cargo test` for the other crates, and the
  full browser and Playwright suites.

## Open Gaps
- Before taking `download-artifact` 8, make the unpack step of `goat2-release.yml` accept the flat layout and add a test that
  ties the download path to it. Before taking `pnpm/action-setup` 6, get a green `ci:web` run on a self-hosted runner.
- Find out why the two web tests fail with `jsdom` 31.3.0 before taking it.
- Port the speech engine to transcribe.cpp 0.6.0, and make the two functions compile with the newer React Compiler, before
  taking those updates. Dependabot proposes both again in a weekly run.
- The new action majors are proven only by lint and by reading their release notes until CI runs them. The release,
  promote and rollback workflows do not run on a pull request.
