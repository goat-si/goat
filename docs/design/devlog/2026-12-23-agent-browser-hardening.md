# Agent browser hardening: evaluate guard, permissions, dialogs, popups, downloads, egress

## Goal
An agent's tab cannot reach page secrets through the known indirect ways past the evaluate guard, cannot use a grant a
person gave their own tabs, does not announce itself to page scripts without need, and never hangs or answers "unknown"
where the browser knows the reason. A person's tabs behave as before.

## Baseline & Audit Evidence
Baseline: `origin/goat2` at `041eafec55` (2026-12-22), which holds #7050 (`78084f57a0`).

- Observed: 114 of the 153 refused expressions in `packages/secret-redaction/test/evaluateGuardSinks.json` passed the baseline guard,
  and 9 of its allowed ones (methods named `eval`) were refused.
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
- (lane) A keyword only counts as one when it is no member name (`o.class`), and a value only counts as compared or type-tested
  when nothing calls or indexes it (`1 === Object[k](window)`).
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
Linux x64, 2026-12-22, on the reviewed tree:
- `cd packages/secret-redaction && npx tsc -p tsconfig.json && npx vitest run`: 597 passed, 0 failed.
- `cargo clippy -p goat2-host-screen --all-targets -- -D warnings`: clean. `cargo test -p goat2-host-screen --lib`: 879 passed,
  0 failed, 1 ignored. Both guards run the same case file.
- `cd apps/desktop && npx tsc -p tsconfig.json`: clean.
  `node --test src/preview/*.test.ts src/preview/automation/*.test.ts src/screen/*.test.ts`: 865 passed, 0 failed, 1 skipped,
  2 cancelled. The cancelled two (`reclaims after an abandoned admission expires` and
  `forgets in-memory certificate approvals and clears session hooks on release`) are cancelled on the baseline too.
- Guard cost on `"({" + "a(){},eval(){},".repeat(n) + "})"`: 18 ms at 4K characters, 64 ms at 15K, 70 ms at 60K, 141 ms at 180K.
- 2,761 evaluate expressions found in this repository, old guard against new: 11 newly refused, 1 newly allowed (an object that
  defines methods named `eval`, on purpose).
- Scratch fuzz (mutations of the shared cases, 450,000 expressions): the two guards never differed. Each of the 60,237 valid
  expressions they allowed ran in an empty context with fake secrets, and none read one or ran hidden text. On 60,000 expressions
  the same run found 268 leaks in the baseline guard and 80 in `68712bd555`.
- One existing expectation changed: `evaluateGuardTokenizer.test.ts` held that `'a\'b'` keeps its backslash. Its value is `a'b`.
- First independent review: 0 P0, 1 P1 (`x.eval('document')[k]` read cookies). The P1 is fixed, and its seven expressions are cases.
- Second independent review (`68712bd555`): 0 P0, 3 P1 (`o.class` before a block, `Object[k](window)` after `;` or `?`, raw text of tagged
  templates). All three are fixed in both guards, and their expressions are cases.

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
  `DOMParser` document, and `Object` or `Function` stored from `x.constructor` under another name. Some harmless expressions
  stay refused: a computed tag name, and a constant `innerHTML` write beside a decoder such as `decodeURIComponent`. The refusal
  now names the rules, so the expression can be changed.
