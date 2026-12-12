# P13-PR3: @goat2/oxlint-plugin and the root oxlint config

## Goal

A GOAT 2 oxlint JS plugin (`tools/oxlint-plugin-goat2`, `@goat2/oxlint-plugin`) with seven AST rules, wired into a
root `.oxlintrc.json` that `pnpm lint:oxlint` runs: new code that breaks a rule fails the run, the code that broke one
before the plugin landed is listed as a per-file `warn` baseline for P13-1..P13-5 to burn down, and the rules behave
the same on Windows and POSIX paths.

| Rule | What it reports |
|---|---|
| `goat2/store-selector-hygiene` | store hooks without a selector, identity selectors, whole keyed-map subscriptions, fresh allocations without a shallow comparison |
| `goat2/ime-enter-guard` | Enter handlers on text inputs, textareas, contentEditable elements and listed wrappers without an IME composition guard |
| `goat2/no-quadratic-buffer-concat` | loop-carried `Buffer.concat`, typed arrays regrown by their own length, string appends on stream accumulators |
| `goat2/no-inline-schema-compile` | `Schema.Struct`, `z.object`, `new RegExp` in render bodies, hooks and per-frame handlers |
| `goat2/no-raw-host-wire-bypass` | raw sockets and host command-channel imports in `apps/{web,mobile}/src/features/` |
| `goat2/no-unregistered-mcp-tool` | MCP tools defined by hand in TypeScript bridges instead of coming from the generated catalog |
| `goat2/no-hermes-unsupported-apis` | Hermes-missing Intl members and globals, GC-dependent weak references, `import()` in components and hooks |

## Baseline & Audit Evidence

- Base: `origin/goat2` `86f767ced8` (2026-12-12). Work started on `81ceb9da6f8`; the branch was rebased onto
  `86f767ced8` before it was pushed, after P13-0 (#5502) and #5509 landed.
- Observed: the repository had no oxlint config, no lint script and no `tools/` folder. oxlint 1.89.0 and
  `@oxlint/plugins` 1.89.0 were already in `pnpm-lock.yaml` as dependencies of vite-plus 1.4.0.
- Observed in the installed oxlint 1.89.0: JS plugins load through `jsPlugins`, `oxlint/plugins-dev` ships a
  `RuleTester`, rule types come from `@oxlint/plugins`, and TypeScript plugin files load only on Node 22.18+ (the
  config schema's `jsPlugins` description). A Windows lane machine runs Node 22.14.
- Observed: rule ASTs have `parent` links, no ParenthesizedExpression, `ChainExpression` / TS wrappers kept;
  `context.filename` is absolute with the platform separator; `sourceCode.scopeManager.globalScope.through` holds
  unresolved references (type-only ones included); an `overrides` entry that sets only a severity resets the rule's
  options to their defaults (observed on the root run: `<Input>` findings disappeared until the entry repeated
  `components`).
- Read: `apps/mobile/src/hermesRuntimeSafety.test.ts` (reachability scan from the phone entry with a `hermes-safe:`
  marker); rule 7 reuses its marker and Intl/global lists as a per-file check and does not replace it (the test also
  covers `URL.canParse`, `Array.fromAsync` and `crypto`).
- Read: `scripts/lib/mcp-catalog-codegen.ts` and `crates/goat2-engine-sdk/src/pi/pi-goat-mcp-extension.ts`: the only TS
  bridge registering MCP tools forwards what `listTools()` returns (no hand-written tools).
- Read: P13-0's `scripts/lib/ratchet-perf-safety.ts` (landed): count ratchets `hot-map-subscriptions` (31),
  `ime-enter-guard-missing` (31), `loop-string-concat` (217) and `mobile-unsafe-dynamic-imports` (92) with broader
  definitions over `apps/*/src` and `packages/*/src`. The plugin's rules are narrower, accept the same fixes and budget
  nothing; no ratchet counts files under `tools/`. P13-0's layer check reads `package.json` files under `apps/` and
  `packages/` only, so a package under `tools/` needs no layer (`check-frontend-layers.py`: 0 packages without a layer).

Measured findings, every rule at `warn` over the repository:

| Run | store | ime | quadratic | schema | wire | mcp | hermes | total |
|---|---|---|---|---|---|---|---|---|
| first rule draft (`81ceb9da6f8`) | 16 | 4 | 10 | 0 | 2 | 0 | 1 | 33 |
| after the false-positive fixes below | 16 | 4 | 5 | 0 | 2 | 0 | 0 | 27 |
| root config, snapshot hooks listed (14 baselined) | 3 | 4 | 5 | 0 | 2 | 0 | 0 | 14 |
| after review round 1 (`86f767ced8`, 11,447 files) | 3 | 6 | 6 | 0 | 0 | 0 | 0 | 15 |
| after review round 2 (`InputGroupInput` listed) | 3 | 7 | 6 | 0 | 0 | 0 | 0 | 16 |

False positives found by reading each hit and fixed in the rules: line splitters that drain their buffer
(`apps/desktop/src/hostSupervisor.ts`, `apps/desktop/src/cua/cuaSafetyBridge.ts`), a bounded overlap window
(`scripts/release/verify-binary-format.ts`), the guarded `Intl.Segmenter` read in
`apps/mobile/src/features/goat-bot/goatBotAvatarPicture.ts`, and (review round 1) the two RPC HTTP helper imports in
`apps/mobile/src/features/cloud/linkEnvironment.ts` and `apps/mobile/src/features/voice-input/mobileSpeechRequest.ts`.
The 13 snapshot-hook hits are hooks without a selector parameter and go to `selectorlessHooks`. Round 1 added three real
findings to the baseline: `<Input>` Enter handlers in `apps/web/src/components/files/pdf/PdfFilePreview.tsx` and
`apps/web/src/forge/V1PullRequestsToolbar.tsx` (the root config now lists the web `Input` and `Textarea` wrappers),
and `stdout += String(chunk)` in `scripts/release/windows-update-e2e.ts`. Round 2 added `InputGroupInput` (it renders the web
`Input`) and with it `apps/web/src/components/files/FileGoToLine.tsx`.

## Decisions

- Plain ES modules with JSDoc types and `checkJs` (lane): oxlint loads the plugin on every supported Node without type
  stripping; `tsc` still checks it against `@oxlint/plugins`.
- oxlint lives in the tool package only and `pnpm lint:oxlint` runs its binary (lane): a root `oxlint` dependency made
  pnpm resolve oxlint's optional `vite-plus` peer at the root and re-resolved `vitest` peers in ten importers
  (+344/-68 lockfile lines). The tool-only dependency is additive (+244/-0: the new importer and new snapshots, all
  marked optional, none changed).
- Built-in oxlint plugins and categories are off in the root config (lane): the run reports the goat2 rules only.
- Severity `error`, legacy findings as per-file `warn` overrides that only shrink (brief). Each override repeats the
  rule's options because oxlint replaces them; the entry relaxes the whole rule for its file, so burn-down lanes fix
  the file and delete the entry.
- Wire rule (lane, review round 1 P1): it covers the host command channel. HTTP helpers are a separate data plane and
  stay allowed: the client-runtime RPC barrel is checked by imported name (its `rpc/http.ts` exports pass, the session
  API does not), and the Pen HTTP tunnel and Pen fetch are not in the defaults (`forbiddenImports` can add them).
- Hermes rule (lane): `crypto` is not reported (the shared packages use WebCrypto on web; the reachability test owns
  it); a member read is reported only where it would throw; reads stored in a local are followed to its calls; guards
  count only in the direction that proves the API exists (review round 1).
- A capitalized function in a .jsx/.tsx file counts as a component when it renders JSX or calls a hook (review round 1).
- Every rule skips tests, harnesses and fixtures unless `checkTests` is on.

## Reviews

Round 1 on `038760be21` (local, before the PR): codex `xai/grok-4.7` xhigh, VERDICT FAIL with one P1 (the wire rule
flagged the RPC barrel's HTTP helpers), and codex `anthropic/claude-opus-5-5` xhigh, VERDICT PASS (the same item as a
P2). Fixed in this branch: the P1; Hermes guard direction, global-object casts, assigned reads and destructuring
defaults; Pen and GOAT 2 wire codec specifiers; RPC deep paths narrowed to client/session/protocol; `.tool()` only on
MCP server objects and computed-name registrations with inline schemas; `isImeComposingEvent` as a default guard,
composition names tightened, `["Enter"].includes(...)` and `<motion.input>`; `Input`/`Textarea` wrappers in the root
config; prepends, `String(chunk)`, template literals and uninitialized accumulators; `.slice()` copies and computed
`["threadsById"]` selectors; the component heuristic; this entry's base and `NOT RUN` lines.

Round 2 on `588919d313` (same reviewers, continued): both VERDICT PASS, the P1 confirmed fixed. Fixed after round 2,
before the PR opened: the Hermes guard check treated a false condition as the plain inverse of a true one, which
rejected early exits like `if (!Intl.Segmenter || text.length === 0) return` (P2, a regression from the round-1 fix;
`proves(test, outcome)` now combines && and || per outcome); a side-effect import of the RPC barrel; non-text
`type`s on listed wrappers; `compositionStateRef`-style guard names; `InputGroupInput` listed. Left: an argument-less
`.slice()` on a string field counts as an array copy (P3, rare).

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/p13-pr3-oxlint-plugin` | P13-PR3 lane | `tools/oxlint-plugin-goat2/**`, `.oxlintrc.json`, `package.json`, `pnpm-workspace.yaml`, `pnpm-lock.yaml`, this entry | PR head (base `86f767ced8`, 2026-12-12) |

## Verification Proofs

On a Windows lane machine (Node 22.14, pnpm 12.14.0), base `86f767ced8` plus this branch:

- `pnpm --filter @goat2/oxlint-plugin test` -> 232 tests, 232 pass, 0 fail (oxlint RuleTester cases for all seven
  rules with Windows relative and absolute paths, the path helpers, the plugin export, and four live CLI runs on
  generated fixtures).
- RED: the same suite on a copy whose seven rules' `create()` return `{}` -> 111 of 232 fail: all 107 invalid cases
  and the 4 CLI runs; the 121 valid and helper tests pass.
- `pnpm --filter @goat2/oxlint-plugin typecheck` -> exit 0 (src and tests).
- `pnpm lint:oxlint` -> exit 0 over 11,447 files, 16 warnings (the baseline), 0 errors.
- Ratchet table of `scripts/check-ratchets.ts` (`measureRepoRatchets` + `evaluateRatchets`) -> 0 of 50 fail;
  `node scripts/mcp-catalog-codegen.ts --check` in sync; `node scripts/audit-unwired-seams.ts` pass;
  `check-frontend-layers.py` ok; `check-discipline.ts` 0 findings; `pnpm install --frozen-lockfile` exit 0.

NOT RUN: `pnpm check:ratchets` end to end passing on Windows: it exits 1 there because 7 of 28 tests in P13-0's
`scripts/lib/frontend-layers.test.ts` fail on Windows (CRLF output against `\n` regexes, a Python startup warning
inside parsed JSON); this branch touches no `scripts/` file, and the ratchet table that step gates is green.
NOT RUN: `pnpm -r typecheck` across every package locally (Fast TypeScript checks runs it on the PR).
NOT RUN: Linux and macOS local runs of the plugin tests and `pnpm lint:oxlint`.

## Open Gaps

1. CI does not run `pnpm lint:oxlint` or the plugin tests yet: `.github/workflows/ci.yml` is outside this brief. Next
   step: add both to the Fast TypeScript checks job (about 4 s together).
2. Baseline burn-down (P13-1..P13-5): 3 store-selector, 7 IME and 6 quadratic findings in 14 files, listed in
   `.oxlintrc.json` `overrides`.
3. `apps/web/src/features/` does not exist yet, so the wire rule checks mobile features only until web code moves
   into feature units (the P13 lattice); web sockets outside `host/` (voice, device streams) are not covered.
4. `selectorlessHooks` lists snapshot hooks by name: a new store-named snapshot hook in another file needs an entry.
5. Review round 1 P2/P3 left for later: per-frame callbacks or helpers declared in a render and passed by name
   (`const onScroll = ...`), anonymous default-export components, handlers passed through `useMemo` or a ternary,
   rest-spread selectors, `.concat` allocations on arrays, and `*ById` fields that hold functions.
6. Windows: P13-0's `scripts/lib/frontend-layers.test.ts` fails 7/28 on Windows (owner of P13-0).

