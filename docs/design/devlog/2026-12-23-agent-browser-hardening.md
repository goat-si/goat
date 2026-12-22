# Agent browser hardening: evaluate guard, permissions, dialogs, popups, downloads, egress

## Goal
An agent's tab cannot reach page secrets through the known indirect ways past the evaluate guard, cannot use a grant a
person gave their own tabs, does not announce itself to page scripts without need, and never hangs or answers "unknown"
where the browser knows the reason. A person's tabs behave as before.

## Baseline & Audit Evidence
Baseline: `origin/goat2` at `041eafec55` (2026-12-22), which holds #7050 (`78084f57a0`).

- Observed: 67 of the 91 refused expressions in `packages/secret-redaction/test/evaluateGuardSinks.json` passed the baseline guard,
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
- (lane) `obj.eval(...)` is allowed only when every argument is a constant that itself passes the guard as code. The receiver
  can be a named frame the analysis cannot see, so an argument it cannot read stays refused.
- (lane) A dynamic tag name in `createElement` is refused, as a dynamic key on `document` already is.
- (lane) Electron checks a cross-origin subframe's permission without contents. The embedding origin decides whose tab it is, so
  copy buttons in a person's embedded frames keep working.
- (request) `window.prompt()` sits on `Window.prototype`. Popups get their own preload that holds only that function.
- (lane) An agent-driven page needs no gesture for `window.open()` and may hold 12 live popups (a person's page: 4). The next
  one is refused with a notice in the tab's recent alerts.
- (lane) Worker requests stay under the agent rules for 5 minutes after the last agent tab leaves, Chromium's longest service
  worker event. After that only workers of a site an agent showed stay guarded, while no open tab shows that site.
- (lane) Downloads refused before they start are kept apart from the person's history (64 at most).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_bu2_desktop_sec_eval_perms_stealth` | Browser hardening lane | All of the above | see the PR (2026-12-23) |

## Verification Proofs
@@PROOFS@@

## Open Gaps
- A sign-in page reached by a redirect, or loading before its guest attached, reads the clean user agent until it has loaded.
  In a window a page opened, scripts keep the clean one, because Chromium applies a window's own user agent only to loads the
  browser starts. The request header is right in both cases.
- `prompt` on the prototype differs from Chromium's own shape, so a page that looks for it can tell.
- Console messages of a document that was left before anyone read the logs are gone.
- The evaluate guard remains a static check. It cannot see values that arrive from the page itself.
