# V1 Cut 3E: packages/v1/shared dead-module prune and pure moves to @goat2/client (2026-12-11)

Lead session (Opus 5.5) on cc-03, GOAT-managed worktree from `origin/goat2` `a167c2cf84`, merged with
`f847896944` (#5140) before the final gates. Precedents: Cut 2A
([2026-12-10-overnight-cut2a-v1-seam-reduction.md](./2026-12-10-overnight-cut2a-v1-seam-reduction.md)), Cut 3A
([2026-12-10-v1-cut3a-work-log-client.md](./2026-12-10-v1-cut3a-work-log-client.md)) and the client-runtime prune
([2026-12-11-client-runtime-dead-code-prune.md](./2026-12-11-client-runtime-dead-code-prune.md)).

## Goal and limits

Delete the `packages/v1/shared` modules nothing calls, then move the next pure modules into
`packages/goat2-client/src/shared/` behind thin v1 re-export shims and repoint `apps/mobile/src` to
`@goat2/client/*`. Untouched: every file open PR #5122 (Cut 2C, `goat2_cut2c-mobile-shared-to-client`) changes or
deletes, lifted `apps/web/src/v1/**` files, `scripts/test-v1-lift.sh`, `apps/desktop` (it does not depend on
`@goat2/client`).

## Audit

Baseline: 474 files under `packages/v1/shared/src` (262 production, 212 test or kit). Observed with a scratch
reachability script (not committed):

- Roots: every `@goat/shared/<subpath>` specifier outside the package (resolved through `package.json` exports, then
  `src/<subpath>.ts`), every relative import from outside landing in `src/`, and every `packages/(v1/)shared/src/...`
  path named by tooling (`scripts/v1-lift.d/*.txt` incl. `dir:` lines, alias maps, tsconfig paths, vite configs,
  `scripts/**`). Markdown, Rust comments and the package's own tests are not roots; TypeScript under `crates/` is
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

Moved 22 modules into `packages/goat2-client/src/shared/`, each with a kebab-case subpath export. Each v1 file is now a
re-export shim recorded with its SHA-256 in `scripts/v1-lift.d/cut3e_client.txt` or `cut3e_client_typed.txt`, so lifted
web files stay byte-identical:

| Group | Modules (subpath) | How |
|---|---|---|
| Pure (no outside imports) | `goat-bot-preview-text`, `semver`, `source-control`, `release-resource`, `cli-release`, `qr-code`, `array`, `keybinding-option-glyphs`, `goat-mcp-tool-label`, `theme-css-errors`, `cli-path` | copied as is; `cliPath` takes `string` and a plain env record for `NodeJS.Platform` / `ProcessEnv` |
| Contract types only | `changed-file-kind`, `terminal-labels`, `inline-skills`, `opencodex-compat`, `goat-bot-names`, `goat-bot-templates`, `thread-pull-requests`, `composer-pull-request-matches`, `pull-request-composer-trigger` | local structural types, generic where a function returns its input; each shim has a compile-time `Assert` that the contract types still fit, and keeps v1's contract-typed `PullRequestCompletion`, `PullRequestCompletionSupport` and `ComposerPullRequestMatch` |
| Contract values | `preview-viewport` (`PREVIEW_VIEWPORT_PRESET_IDS`), `orchestration-timing` (`isOrchestrationV2WorkActive`, subagent status union) | copied; `previewViewport.contract.test.ts` and `orchestrationTiming.contract.test.ts` in v1 pin them to the contract at runtime, and the shims assert the literal unions are equal both ways. Mutation check: dropping a preset id and the `waiting` status failed both tests and typecheck (3 errors); restored, they pass |

- Tests of moved modules moved beside the client copy (`vitest` imports); `cliPath.test.ts` stays in v1 because it
  drives v1 host helpers.
- `apps/mobile/src`: 22 files (2 of them tests) now import the moved modules from `@goat2/client/*`.
  `PullRequestMentionSuggestions.tsx` names `PullRequestCompletion<PullRequestActor, PullRequestReferenceCandidate>`
  because its rows read the avatar and the reference state. `apps/desktop` keeps `@goat/shared` (it does not depend
  on `@goat2/client`).
- Skipped `orchestrationV2ManualContinuation`: its maps are keyed on branded `RunId`/`MessageId` over the whole v2
  projection; a structural copy would have to re-type that projection. Also not moved: `gitPatchPath`
  (`TextEncoder`), `parseUrl` (`URL`), `png` (`Buffer`), `chartJson` (1,805 lines, over the 750-line limit).
- No moved module is imported by `scripts/*.ts` (those import only `mobileAppIdentity.ts`, `macosGit.ts`, `shell.ts`), so
  the bare-Node guard does not apply.
- Workers: two Codex `gpt-6.1-terra` (high) tasks in GOAT worktrees did slice A (all 11) and 4 of slice B; the lead
  moved the other 7.

