# V1 Cut 3E: packages/v1/shared dead-module prune and pure moves to @goat2/client (2026-12-11)

Lead session (Opus 5.5) on cc-03, GOAT-managed worktree from `origin/goat2` `a167c2cf84`, merged with
`f847896944` (#5140) before the final gates. Precedents: Cut 2A
([2026-12-10-overnight-cut2a-v1-seam-reduction.md](./2026-12-10-overnight-cut2a-v1-seam-reduction.md)), Cut 3A
([2026-12-10-v1-cut3a-work-log-client.md](./2026-12-10-v1-cut3a-work-log-client.md)) and the client-runtime prune
([2026-12-11-client-runtime-dead-code-prune.md](./2026-12-11-client-runtime-dead-code-prune.md)).

## Goal and limits

Delete the `packages/v1/shared` modules nothing calls, then move the next pure modules into
`packages/goat2-client/src/shared/` behind thin v1 re-export shims and repoint `apps/mobile/src` to
`@goat2/client/*`. Untouched: every `packages/v1/shared/src` file open PR #5122 (Cut 2C,
`goat2_cut2c-mobile-shared-to-client`) changes or deletes, lifted `apps/web/src/v1/**` files,
`scripts/test-v1-lift.sh`, `apps/desktop` (it does not depend on `@goat2/client`).

Overlap with #5122 that the second branch to land resolves: `packages/v1/shared/package.json` (both remove exports),
`packages/goat2-client/package.json` (both append exports), `docs/v1-lift-inventory.md` (regenerate with
`python3 scripts/v1-lift.py`), and adjacent import lines in three mobile files that import modules from both cuts:
`apps/mobile/src/features/terminal/terminalMenu.ts`, `features/threads/ComposerCommandPopover.tsx` and
`lib/threadActivity.ts` (keep both repoints).

## Audit

Baseline: 474 files under `packages/v1/shared/src` (262 production, 212 test or kit). Observed with a scratch
reachability script (not committed):

- Roots: every `@goat/shared/<subpath>` specifier outside the package (resolved through `package.json` exports, then
  `src/<subpath>.ts`), every relative import from outside landing in `src/`, and every `packages/(v1/)shared/src/...`
  path named by tooling (`scripts/v1-lift.d/*.txt` incl. `dir:` lines, alias maps, tsconfig paths, vite configs,
  `scripts/**`). Markdown, comment lines in source files (provenance notes such as `apps/desktop/src/shell/cliPath.ts`'s
  "Adapted from GOAT v1 packages/shared/src/cliPath.ts"), this cut's own lift lists and the package's own tests are not
  roots; TypeScript under `crates/` is
  (`crates/goat2-parity/v1-runner` imports `testing/nodeServicesWithCrypto.ts`, which therefore stays). Every file
  #5122 touches counts as a root, so nothing it still imports is removed under it.
- Internal edges: relative, self-package, `vi.mock`, `require` and dynamic imports.
- Safety net: a repo-wide word search for each candidate's basename outside `src/`, docs and Markdown. The remaining hits
  are Rust provenance comments, Go code and unrelated identifiers (`logging`, `symlink`, `sshDestination` fields).
- Result: 59 production modules unreachable, 45 tests that import only them, and 8 more tests whose subject is one of
  them (they also import a live helper such as `HostProcess.ts`). After the prune the same script reports 0 unreachable
  production files outside #5122's set.

## Decisions (prune)

- Deleted 59 modules, 53 tests, one test case and 44 `package.json` exports (114 files, 24,894 lines). By area:
  the GOAT 1 server's Node SQLite client, writer, reader pool and workers (`nodeSqlite*`, `sqlite*`, `readerAdmission*`,
  `slowSqlOperations`, `timedShutdownPhase`); computer-use driver manifests and actions (`cuaDriver*`,
  `computerUse{Actions,Observation,Windows}`, `actionOutcomeSafety`); Effect workers and process helpers
  (`KeyedLock`, `KeyedCoalescingWorker`, `DrainableWorker`, `AgentScope`, `PtyAdapter`, `forkInScope`, `Net`,
  `processErrorNet`, `envTrampoline`, `toolPriority`, `nodeRuntime`, `appImageRuntimeEnv`, `atomicWrite`, `symlink`);
  observability (`observability`, `otelEnvironment`, `traceSink`, `logging`, `urlCredentialRedaction`); relay and
  desktop leftovers (`relayClient`, `desktopAppControl`, `desktopBootstrapToken`, `devHome`, `appLinks`); and
  `agentAwareness`, `boundedLines`, `cliArgs`, `commandActions`, `generatedImageMarkdown`, `mcpResponsePayloads`,
  `opencodexRelease`(+`Pins`), `runtimeManifest`, `schemaYaml`, `sshDestination`, `testing/lazyChildProcessSpawner`,
  `testing/loopbackHttpServer`.
- `testing/testTempSandbox.test.ts` lost its case that sized the deleted desktop app-control sockets; the kit's other
  cases stay.
- Kept for a follow-up after #5122 lands: `goatHome.ts`, `errorGuards.ts`, `codexAuthHandoff.ts` and
  `providerAuthReturnUrl.ts` are only reached from files #5122 deletes (`desktopAppServer.ts`, `codexAuthCallback.ts`).


## Decisions (moves to @goat2/client)

`@goat2/client` may import only its own files and `@goat2/contracts-rs`, with `lib: ["ESNext"]` and no ambient types,
so a module moves only when nothing it reaches needs `@goat/contracts` values, Effect, npm packages or Node/DOM globals.
Every other live module was scanned; most import `@goat/contracts` values, Effect or remark/unified and stay.

Moved 20 modules into `packages/goat2-client/src/shared/`, each with a kebab-case subpath export. A v1 file that still
has callers is now a re-export shim recorded with its SHA-256 in `scripts/v1-lift.d/cut3e_client.txt` or
`cut3e_client_typed.txt`, so lifted web files stay byte-identical. Four v1 files whose only callers were the repointed
mobile imports (`releaseResource`, `goatBotTemplates`, `composerPullRequestMatches`, `pullRequestComposerTrigger`) are
deleted with their exports instead of kept as shims:

| Group | Modules (subpath) | How |
|---|---|---|
| Pure (no outside imports) | `goat-bot-preview-text`, `semver`, `source-control`, `release-resource`, `pairing-code`, `array`, `keybinding-option-glyphs`, `goat-mcp-tool-label`, `theme-css-errors` | copied as is; `releaseResource` declares its channel union instead of importing `cliRelease` |
| Contract types only | `changed-file-kind`, `terminal-labels`, `inline-skills`, `opencodex-compat`, `goat-bot-names`, `goat-bot-templates`, `thread-pull-requests`, `composer-pull-request-matches`, `pull-request-composer-trigger` | local structural types, generic where a function returns its input; each remaining shim has a compile-time `Assert` that the contract types still fit (where the shim was deleted, mobile passes contract values into the client functions, so its typecheck catches drift); v1 keeps v1's contract-typed `PullRequestCompletion`, `PullRequestCompletionSupport` and `ComposerPullRequestMatch` |
| Contract values | `preview-viewport` (`PREVIEW_VIEWPORT_PRESET_IDS`), `orchestration-timing` (`isOrchestrationV2WorkActive`, subagent status union) | copied; `previewViewport.contract.test.ts` and `orchestrationTiming.contract.test.ts` in v1 pin them to the contract at runtime, and the shims assert the literal unions are equal both ways. Mutation check: dropping a preset id and the `waiting` status failed both tests and typecheck (3 errors); restored, they pass |

- Tests of moved modules moved beside the client copy (`vitest` imports).
- `apps/mobile/src`: 22 files (2 of them tests) now import the moved modules from `@goat2/client/*`.
  `PullRequestMentionSuggestions.tsx` names `PullRequestCompletion<PullRequestActor, PullRequestReferenceCandidate>`
  because its rows read the avatar and the reference state. `apps/desktop` keeps `@goat/shared` (it does not depend
  on `@goat2/client`).
- Skipped `orchestrationV2ManualContinuation`: its maps are keyed on branded `RunId`/`MessageId` over the whole v2
  projection; a structural copy would have to re-type that projection. Also not moved: `qrCode` (a vendored QR encoder with 50 non-null assertions, which the client's
  `non-null-assertions` ratchet (0) forbids, and no client-side caller), `gitPatchPath`
  (`TextEncoder`), `parseUrl` (`URL`), `png` (`Buffer`), `chartJson` (1,805 lines, over the 750-line limit).
- No moved module is imported by `scripts/*.ts` (those import only `mobileAppIdentity.ts`, `macosGit.ts`, `shell.ts`), so
  the bare-Node guard does not apply.
- Workers: two Codex `gpt-6.1-terra` (high) tasks in GOAT worktrees did slice A (11 modules) and 4 of slice B; the lead
  moved the other 7.
- `opencodexCompat`'s three non-null assertions became explicit checks with the same result for every version the
  module compares (the regex always yields three numbers; the minimums are constants).
- Second prune pass (found by `ts-orphan-exports-and-stubs` 316 / 302 after the moves): `cliPath.ts` had no caller
  (desktop keeps its own adapted copy; only a provenance comment named the v1 file), so v1 `cliPath.ts` and its test and
  the client copy are deleted. `cliRelease.ts` was reachable only through `releaseResource`'s `releaseChannelOf`, which
  only its own test called; both are deleted and `releaseResource` keeps `releaseResourceAttributes`. The ratchet is
  back at or under its baseline.


## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_cut3e-v1-shared-prune-client` | Cut 3E lead (cc-03) | prune + moves above, merged with `origin/goat2` `30b04c1eb1` | this entry's commit (2026-12-11) |
| `goat2_cut2c-mobile-shared-to-client` (#5122) | Cut 2C | overlap listed under Goal and limits | open |

## Verification Proofs

Observed on the branch tip after merging `origin/goat2` `30b04c1eb1` (net change against the merge base: 195 files,
+1,645 / -26,398; `packages/v1/shared/src` 474 -> 332 files):

- `pnpm -r --workspace-concurrency=1 typecheck` -> exit 0 (web incl. `tsconfig.v1.json`, mobile, desktop, forge-helper,
  client, v1 packages).
- `pnpm check:ratchets` -> exit 0: `goat2-client-impure-imports` 0 / 0, `non-null-assertions` 0 / 0,
  `ts-orphan-exports-and-stubs` 302 / 302.
- `pnpm check:parity` 0 findings; `pnpm check:i18n` 0 new; `python3 scripts/v1-lift.py --check` 0 problems;
  `bash scripts/test-v1-lift.sh` ok; `node scripts/check-discipline.ts <merge-base> HEAD` 0 findings.
- `@goat2/client` vitest: 155 files, 1,637 tests passed. `@goat/shared` (`vp test`): 146 files passed, 1 skipped;
  1,962 tests passed, 5 skipped (the same skips as before the change). `apps/mobile` tests beside every changed mobile
  file: 9 files, 103 tests passed. `packages/v1/client-runtime` `src/authorization` (the `pairingCode` caller): 6 files,
  67 tests passed.
- Reachability rerun on the tip (comment lines and this cut's lift lists excluded as roots): 0 unreachable production
  files outside #5122's set.
- Review: Codex `gpt-6.1-terra` (high). A first full-scope round stopped early with one P2 (the #5122 mobile overlap,
  recorded above) and no verdict; split rounds then gave R1 prune reachability PASS and R2 moves PASS, no P0/P1, on
  `b6a3ccbb93`. The later ratchet-driven commit (`cliPath`/`cliRelease`/`releaseChannelOf` prune, `qrCode` kept in
  v1, `pairingCode` moved, `opencodexCompat` without non-null assertions) got the lead's check above, not a third round.

NOT RUN: iOS Simulator / Android emulator evidence for the `apps/mobile` import repoints (cc-03 is Linux; the PR
Evidence check needs a Mac to boot `GOAT Dev iPhone` per `.agents/skills/test-goat-mobile/SKILL.md`); full CI
(`scripts/ci-full.sh`); the whole `apps/mobile` suite (only tests beside changed files ran).

