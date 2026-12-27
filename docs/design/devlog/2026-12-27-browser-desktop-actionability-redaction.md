# Desktop browser: reachable targets, masks and routes

## Goal
On the desktop browser, an agent's click, typing or fill lands on the element it named or is refused with a reason. A
screenshot or recording never shows a password, a card number or a value GOAT filled.

## Baseline & Audit Evidence
Baseline `fb11b89e2e` (2026-12-27).

- Observed, headless Chrome: a full-page picture of a page 3,000 px wide that reads from right to left showed a password
  field unmasked. The field lies left of the scroll origin, so its mask was clipped away.
- Observed, headless Chrome: a full-page capture keeps the scroll offset, draws the whole document and draws a fixed
  element at its scrolled place. Masks therefore move by the scroll offset.
- Observed: `src/{preview,screen}` tests at the baseline had 1,285 passed, 0 failed, 2 cancelled, 1 skipped.

## Decisions
- A scroll takes nothing over once a tab went back to the agent by itself, but the person may still type where they
  clicked until the agent acts. This keeps the behaviour of #7493 (lane proposal, approved by the coordinator).
- Text from `::before` and `::after` is judged by the rules used for all other text. It is masked where it is drawn,
  because a tooltip often stands beside its element. If that place cannot be worked out, the capture is refused.
- A full-page picture of a page that starts left of its scroll origin is refused when it masks something. Chrome moves
  the elements of such a page during the capture, so masks cannot be placed.
- No agent route is added to a page that may hold a filled secret, and no secret is filled where a route is active or has
  answered a request with the agent's content.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/browser-w3-desktop-actionability-redaction` | WAVE3-BROWSER-B4 | desktop browser, `clickTargetProbe.ts` | code `d0a959af59` (2026-12-27) |

## Verification Proofs
- `node --test` on `src/screen` and `src/preview/automation` at `d0a959af59`: 624 passed, 0 failed.
- `node --test` on all of `src/{preview,screen}` at `03b49c2a44`: 1,319 passed, 0 failed, 2 cancelled, 1 skipped.
- Independent review of `f340de6c47`: no P0, one P1 (an emulation that stopped halfway stayed on), fixed in `d0a959af59`.
- NOT RUN: packaged Electron app, a person's pass through the UI, macOS and Windows, repo-wide suites.

## Open Gaps
- Recordings read generated text again every 250 ms. A change that nothing reports, such as a hover style, can be visible
  until then.
- With 5,000 elements that carry generated text, one such read took 55 to 88 ms in headless Chrome.
