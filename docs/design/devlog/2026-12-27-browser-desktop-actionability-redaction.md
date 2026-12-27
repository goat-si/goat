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
- Setting an emulation and clearing it run one at a time per tab. A new one is refused while a clear is still pending.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/browser-w3-desktop-actionability-redaction` | WAVE3-BROWSER-B4 | desktop browser, `clickTargetProbe.ts` | code `b586721537` (2026-12-27) |

## Verification Proofs
- `node --test` on all of `src/{preview,screen}` at `b586721537`: 1,320 passed, 1 failed, 2 cancelled, 1 skipped. The failure is
  the file chooser test under Open Gaps.
- `packages/browser-core` at `b586721537`: typecheck clean, 9 tests passed.
- Desktop typecheck, `check:ratchets`, `check-discipline`, oxlint on the changed files and `git diff --check`: clean.
- Independent review, three rounds, no P0. Round 1 (`f340de6c47`) found one P1, an emulation that stopped halfway stayed on,
  fixed in `d0a959af59`. Round 2 (`10e8d5bbb4`) found one P1, a late clear undid a newer emulation, fixed in `b586721537`.
  Round 3 (`b586721537`) has no open P0 or P1.
- NOT RUN: packaged Electron app, a person's pass through the UI, macOS and Windows, repo-wide suites.

### Merge of `7444d9056c` (#7537, #7538) into the branch, 2026-12-27
- Conflicts in `RecordingRedaction.ts`, `captureRedactionPage.ts` and `captureRedactionTypes.ts`: both sides kept. A capture is void when
  the scroll offset or the pinch zoom changes while it is taken.
- Tests added for what the changes do together: a secret filled into a frame of another origin and routes, in both orders,
  and generated text on a pinch zoomed page.
- `node --test` on all of `src/{preview,screen}` with Node 26.12.1: 1,356 passed, 0 failed, 0 cancelled, 1 skipped. The runs above
  used Node 22.23.4. Their 2 cancelled tests pass on 26.12.1.

## Open Gaps
- "chooses a file through a button in an iframe" in `DesktopFormsChromium.test.ts` fails now and then: 2 of 60 runs at the
  baseline, 3 of 60 on this branch. The upload answers `unknown_after_effect`, as no file chooser opened. The cause is not known.
- Recordings read generated text again every 250 ms. A change that nothing reports, such as a hover style, can be visible
  until then.
- With 5,000 elements that carry generated text, one such read took 55 to 88 ms in headless Chrome.
- A repeated emulate request is answered `unavailable` when a dialog opened in between, where it should get its first answer
  again. The baseline does the same.
