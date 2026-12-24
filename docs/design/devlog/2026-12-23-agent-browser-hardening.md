# Agent browser hardening: evaluate guard, permissions, dialogs, popups, downloads, egress

## Goal
An agent's tab cannot reach page secrets through the known indirect ways past the evaluate guard, cannot use a grant a
person gave their own tabs, does not announce itself to page scripts without need, and never hangs or answers "unknown"
where the browser knows the reason. A person's tabs behave as before.

## Baseline & Audit Evidence
Baseline: `origin/goat2` at `041eafec55` (2026-12-22), which holds #7050 (`78084f57a0`).

- Observed (case file at `d2d5faa457`): 155 of the 211 refused expressions in `packages/secret-redaction/test/evaluateGuardSinks.json` passed the baseline guard,
  and 7 of its allowed ones (methods named `eval`) were refused.
- Observed: the guard exists twice, in `packages/secret-redaction/src` and in
  `crates/goat2-host-screen/src/screen/tabs/cookie_guard`. Both changed, and both now run that one case file.
- Observed (Electron 45.7.0, Chromium 156, scratch probes with a local server):
  - V8 replays the document's stored console messages before it answers `Runtime.enable`.
  - `window.open()` after an await reaches `-add-new-contents` with no user gesture.
  - Changing the user agent reloads the old page in `will-navigate` and `will-redirect`, loads the new one twice in
    `did-navigate`, and aborts the main process in `did-redirect-navigation`. `did-start-navigation` and `did-stop-loading`
    are safe, also for a POST, history moves and a page still loading.
  - Chromium's own `alert`, `confirm` and `prompt` are own properties of the window, not of `Window.prototype`.

## Decisions
- (lane) `obj.eval(...)` is allowed only when every argument is a number or a string of plain arithmetic. The receiver can be a
  window the analysis cannot see, and then even `obj.eval('document')` hands back a value whose keys are not checked.
- (lane) String escapes are decoded as V8 reads them. Before, `document['cook\ie']`, octal escapes, an escaped line break and a
  zero-padded `\u{...}` passed both guards.
- (lane) A tagged template is judged by its decoded text and by its raw text, because the tag can use either
  (`String.raw` gives the raw one).
- (lane) A value only counts as compared or type-tested when nothing calls or indexes it (`1 === Object[k](window)`).
- (lane) A method named `eval` may be defined in an object literal only. In a class body the guard cannot tell a definition from a
  call before a block (a field named `class`, then `static {`), so that stays refused, as on the baseline.
- (lane) Six rules find aliases the baseline did not: `Object.create`, `new Proxy`, a callback after a spread, a statement ended by a
  line break (`const d = document`, then `d[k]`), a frame's window or document read off a known document, and a name in
  `?.['name']`, which only the baseline's Rust guard read. A name can stand for a document and a window, and a new alias of one kind
  can hide the other. So where a rule was used, the guard looks again: with only the `?.['name']` rule, if another one was
  used, and with none. It refuses an expression if any look does. The last two looks read aliases as the baseline's
  Rust and TypeScript guards do.
- (lane) #7078 gave the Rust guard its own rules for network calls, objects that wrap a window or document, and script elements. Where both
  changes cover a form, the stricter answer stands. The TypeScript guard now has the same rules (`evaluateGuardHostAccess.ts`), and
  their expressions are in the shared case file. Six harmless expressions that this branch allowed are therefore refused, as #7078
  refuses them: `new Proxy({}, ...)`, `typeof Proxy`, `Object.create({ a: 1 })`, `Object.create(document)` stored in a variable, and
  `rows.map(Object.values)` or `rows.map(Object.entries)` beside a window or document.
- (lane) A dynamic tag name in `createElement` is refused, as a dynamic key on `document` already is.
- (lane) Electron checks a cross-origin subframe's permission without contents. The embedding origin decides whose tab it is, so
  copy buttons in a person's embedded frames keep working unless an agent's tab shows the same embedding site.
- (request) `window.prompt()` sits on `Window.prototype`. Popups get their own preload that holds only that function.
- (lane) An agent-driven page needs no gesture for `window.open()` and may hold 12 live popups (a person's page: 4). The next
  one is refused with a notice in the tab's recent alerts.
- (lane) Worker requests stay under the agent rules for 5 minutes after the last agent tab leaves, Chromium's longest service
  worker event. After that only workers of a site an agent showed stay guarded, while no open tab shows that site. A request without contents
  that names no site stays guarded as long as there is such a site.
- (lane) Downloads refused before they start are kept apart from the person's history (64 at most).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_bu2_desktop_sec_eval_perms_stealth` | Browser hardening lane | All of the above | see the PR (2026-12-23) |

## Verification Proofs
Linux x64, 2026-12-23, at merge commit `9c812c0e0a`, with `origin/goat2` at `2f3c2e15df` (#7078, #7081, #7083, #7084) merged in:
- `pnpm -C packages/secret-redaction typecheck`: clean. `pnpm -C packages/secret-redaction test`: 602 passed, 0 failed, three runs in a row.
  One earlier run beside other work failed five time limits. Timed alone, the slowest shape of the guard's own limit test took 574 ms
  of its 3 s, about the same as on `goat2`.
- `cargo clippy -p goat2-host-screen --all-targets -- -D warnings`: clean. `cargo test -p goat2-host-screen`: 952 passed, 0 failed,
  1 ignored, and 1 passed in its second test binary. `cargo test -p goat2-secret-redaction`: 23 passed.
- `pnpm -C apps/desktop typecheck`: clean. The desktop test command below: 973 passed, 0 failed, 1 skipped, the same 2 cancelled.
  `ScreenTabEvaluate.test.ts` used `fetch()` as its example of a page side effect. That is refused now, so it clicks a button instead.
- `pnpm check:ratchets`: passed. `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- Case file: 291 refused, 110 allowed, both guards agree on all. `goat2`'s Rust guard passes 73 of the refused ones, its TypeScript guard 235.
- Scratch fuzz, 600,000 mutations: the two guards never differed. One valid expression that `goat2`'s Rust guard refuses is allowed
  (a bare `typeof Function` on the line before `document.createElement('div')`, harmless), apart from those with `eval`. Of the allowed ones, 33
  were flagged in the empty context with fake secrets, all allowed by `goat2`'s Rust guard too: `JSON.stringify` without a replacer, and
  forms listed under Open Gaps.

NOT RUN: an independent review of the TypeScript port of #7078's rules and of this merge. The reviews below ended at `d2d5faa457`
with 0 P0 and 0 P1.
NOT RUN: `scripts/disk-preflight.sh` refuses this machine (no kache, no OpenSSL development files), so the builds ran without its approval.

Before that merge, on Linux x64, 2026-12-22, with `origin/goat2` at `a37029c2f6` (#7069, #7073, #7062, #7080) merged in:
- `cd packages/secret-redaction && npx tsc -p tsconfig.json && npx vitest run`: 602 passed, 0 failed.
- `cargo clippy -p goat2-host-screen --all-targets -- -D warnings`: clean. `cargo test -p goat2-host-screen --lib`: 918 passed,
  0 failed, 1 ignored. `cargo test -p goat2-secret-redaction`: 23 passed. Both guards run the same case file.
- `cd apps/desktop && npx tsc -p tsconfig.json`: clean.
  `node --test src/bootBundle.test.ts src/preview/*.test.ts src/preview/automation/*.test.ts src/screen/*.test.ts`: 973 passed, 0 failed, 1 skipped,
  2 cancelled. The cancelled two (`reclaims after an abandoned admission expires` and
  `forgets in-memory certificate approvals and clears session hooks on release`) are cancelled on the baseline too.
  In one earlier run the suite in `ScreenTabChromium.test.ts` could not remove its temporary Chrome profile after its four tests
  had passed. Run alone it passed 4 of 4 times.
- Guard cost on `"({" + "a(){},eval(){},".repeat(n) + "})"`: 15 ms at 4K characters, 66 ms at 15K, 104 ms at 60K, 166 ms at 180K. The
  slowest shape found, a chain of aliases in reverse order without semicolons, takes 139 ms at 10K and 477 ms at 47K.
- 2,882 evaluate expressions and code spans found in this repository, old guard against new: 16 newly refused, 1 newly allowed (an
  object that defines methods named `eval`, on purpose).
- Scratch fuzz (1,200,000 mutations of the shared cases): the two guards never differed on them. The 151,464 valid expressions they
  allowed ran in an empty context with fake secrets. None that a baseline guard refuses read one or ran hidden text. 29 that the
  baseline allows too did: many call `JSON.stringify` on a window without a replacer, which throws in a browser, and the rest are
  forms listed under Open Gaps. The same run finds the reviewers' P1 forms in the commits they reviewed. Reviewers' own runs did find a few
  differences between the guards, each fixed after that.
- 64,800 combinations of a name reused for a window and a document, with each way to read a member: none that a baseline guard
  refuses is allowed, and the two guards agree on all.
- One existing expectation changed: `evaluateGuardTokenizer.test.ts` held that `'a\'b'` keeps its backslash. Its value is `a'b`.
- First independent review: 0 P0, 1 P1 (`x.eval('document')[k]` read cookies). The P1 is fixed, and its seven expressions are cases.
- Second independent review (`68712bd555`): 0 P0, 3 P1 (`o.class` before a block, `Object[k](window)` after `;` or `?`, raw text of tagged
  templates). All three are fixed in both guards, and their expressions are cases.
- Its second round (`f0d376ba33`): 0 P0, 1 P1 (`eval` in a static block after a field named `class`). Fixed by refusing `eval`
  definitions in class bodies.
- Its third round (`0e81b394ad`): 0 P0, 1 P1 (the first version of the line-break rule lost the alias in
  ``const d = $`iframe`.contentDocument; d[k]``). Fixed by reading
  the whole expression first.
- Its fourth round (`d48c135cd2`): 0 P0, 1 P1 (an alias found by a new rule hid one the baseline used, as in
  `let w = document`, `w.title`, `w = window; w.document[k]`). Fixed by the second look above. Its P2, a frame's window read off
  `document.querySelector(...)`, is closed too.
- Its fifth round (`51b6ea3485`): 0 P0, 1 P1 (`window?.['frame1'][s]`, which only the baseline's TypeScript guard refused). Fixed by making
  the reading of `?.['name']` one of the rules above. While checking it, the fuzz found that `window?.[s]` passed both guards, on the
  baseline too, and later that a spread hid what follows it (`[...document[k]]`, `[...localStorage.t]`). Both are closed as well.
- Its confirmation round (`80a8b841ca`): 0 P0, 1 P1 (without the `?.['name']` rule, the second look lost what the baseline's Rust guard
  read, as in `w = document?.['defaultView']; w.document[k]`). Fixed by the look with only that rule. Its P2, the Rust guard checking a
  name for one kind of host only, is fixed too.
- Its second confirmation (`c88799a756`): 0 P0, 1 P1 (the look with only that rule was skipped where another rule hid the name).
  Fixed by always taking that look when another rule was used. Its P2, one more Rust check that saw only one kind, is fixed.

NOT RUN: macOS and Windows. NOT RUN: the packaged app with a live host. NOT RUN: `cargo test --workspace`.

## Open Gaps
- A sign-in page reached by a redirect, or loading before its guest attached, reads the clean user agent until it has loaded.
  In a window a page opened, scripts keep the clean one, because Chromium applies a window's own user agent only to loads the
  browser starts. The request header is right in both cases.
- `prompt` on the prototype differs from Chromium's own shape, so a page that looks for it can tell.
- Console messages of a document that was left before anyone read the logs are gone.
- While an agent's tab shows a site, a cross-origin frame in a person's tab of that same site cannot write the clipboard either:
  Electron names only the origins for that check, and both tabs give the same ones.
- The evaluate guard remains a static check. It cannot see values that arrive from the page itself, nor text built at run time.
  Still allowed, as on the baseline: active HTML in pieces (`[...].join('')`, or around a value it cannot read), nodes moved in from a
  `DOMParser` document, `Object` or `Function` stored from `x.constructor` under another name,
  an alias set through a condition, a parenthesised target or a function called where it is written
  (`const o = c ? document : 0; o[k]`, `const d = (() => document)(); d[k]`), `{ __proto__: window }` read directly, a frame's window taken by
  `['contentWindow']` or destructured, `Object(document)` stored in a variable,
  `p = window = window.performance`, or its `document` stored in a variable, a named frame read as a member (`window.frame1[s]`), and a
  name that held a document before a window. The guard stops direct reads, not a determined script. Some harmless expressions
  stay refused: a computed tag name, and a constant `innerHTML` write beside a decoder such as `decodeURIComponent`. The refusal
  now names the rules, so the expression can be changed.
