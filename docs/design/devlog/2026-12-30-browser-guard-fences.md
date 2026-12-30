# Browser guard: destructuring, child-frame fence and card fields

## Goal
A page script cannot take an unnamed property off a window, document, navigator or performance object through a
destructuring pattern. Desktop judges a child frame's address by the same built-in rules as the headless browser. Desktop
types no payment card number or security code into a field that `fill_fields.js` takes for a gift, loyalty, rewards,
discount, coupon, promo or voucher field by its name, id, autocomplete, placeholder or aria-label.

## Baseline & Audit Evidence
Baseline `a03f630395249cb94688ba029b7a8e43661c873f`. All of this was observed on 2026-12-30.

- `packages/secret-redaction/src/evaluateGuard.ts:893` and `cookie_guard.rs` judged a pattern only when `=` followed
  it. 69 of the 70 patterns first written into `evaluateGuardPatterns.json` passed the guard, such as
  `(({[k]: s}) => s)(window)` and `for (const {[k]: s} of [window]) s`.
- `apps/desktop/src/preview/automation/Observation.ts:614` knew hosts only. 18 of the 34 fenced addresses in
  `sensitiveSurfaceCases.json` stayed open, such as `/checkout/pay`, `/oauth/authorize`, `accounts.example.com` and
  `js.klarna.com`.
- `AutomationCredentialFill.ts` typed the card number into `giftCardNumber` and the code into `giftCardSecurityCode`
  when those came first in the form.

## Decisions
- One module per language owns every destructuring rule: `evaluateGuardPatterns.ts` and `cookie_guard/patterns.rs`.
- Once the code hands a host object on anywhere, a computed key in any pattern is refused. Following values through calls,
  promises, getters and `arguments` missed cases in review. `const root = document` that is only read from does not count.
- A pattern key that runs text (`eval`, `Function`, the timers, `constructor`) is refused whatever it reads.
- The page rule and the frame rule stay separate. A sign-in path closes a child frame. It does not hide the closed shadow
  roots of a page a person opened, which matches `pierce/snapshot.rs`.
- `sensitive-surfaces.json` is the list Desktop reads. The Rust lists stay in place and the tests compare them with it.
- `otherCardFields.ts` repeats the rule of `fill_fields.js` letter for letter, because browser-core does not export page
  scripts. A test compares the two.

## Verification Proofs
The pull request lists the commands and results for its final head.

- NOT RUN: a packaged Desktop build. The compiled `@goat2/secret-redaction` package was built and loaded instead.

## Open Gaps
Newly refused although harmless:
- A computed key in a pattern on plain data, in a script that also hands a host object on, for example
  `observer.observe(document); const {[k]: v} = row`. `rows.map(r => r[k])` beside such a call was refused before.
- `const {constructor} = el`, `const {setTimeout: delay} = timers`, a `credentials` parameter beside a handed-on host, a
  rest parameter beside a host handed on indirectly (`f(c ? window : 0)`), and a computed key in a script that takes
  `ownerDocument` or `contentWindow` out of a pattern, or keeps `f.contentWindow.document` in a `const`.

Still open in the guard, all of them allowed at the baseline too:
- Member reads the alias rules do not follow: `arguments[0][k]`, `const w = Object(window); w[k]`, `window.valueOf()[k]`,
  `document.body.getRootNode()[k]`, `el['ownerDocument'][k]`, event properties such as `view`, and a name bound by
  `const {contentWindow: w} = frame`.
- `const {Object: {entries: e}} = window; e(window)` and the same with `Reflect`.
- A loop variable named `self` or `top` can hide the window of that name after its loop.

Still different from the headless browser on Desktop:
- `OopifRouting.ts` registers a route for every inner frame and rechecks only the origin when an action runs. A frame at
  `/checkout` inside another site's frame is not observed but still accepts commands.
- The Desktop frame observation does not ask for the hosts a person blocked. The Desktop request guard does.
- A cross-origin frame below the page's own `/checkout` or `/login` frame is still read. `FrameMap::admit` closes it.

Shared by both card fills: a gift card field named only by its visible `<label>`, `aria-labelledby` or `title` is not
recognized.
