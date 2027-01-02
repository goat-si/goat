# Computer use acceptance: tab + Keynote in one cell (lane P3-U)

> Status 2027-01-02: written on 2026-12-01 for one acceptance run. The app card's buttons are now Allow once, Always allow and Deny.

Owner order 2026-12-01 step 5. Runs on juns-macbook-pro in GOAT 2 (Dev) at or after goat2 e517612a847, once Jun has (a) installed Keynote from the App Store and (b) granted Accessibility and Screen Recording to "GOAT 2 Computer Use (Dev)" (lane G sent him the steps; the first app call also raises the prompts and the card). Not on any other lane Mac (no Keynote there).

## The cell

Ask a Codex or Claude thread in Dev: "Use goat_screen_run to open https://en.wikipedia.org/wiki/Goat in a tab, read the article's title and first sentence, then make a new Keynote presentation whose first slide has that title and sentence." The agent writes one cell along these lines:

```js
const tab = await screen.openTab({ url: 'https://en.wikipedia.org/wiki/Goat' });
const page = await tab.read();
const keynote = await screen.app({ bundle_id: 'com.apple.iWork.Keynote' });
await keynote.observe();
// A new presentation from the theme chooser, then the title and body placeholders.
await keynote.menu(['File', 'New']);
await keynote.observe();
await keynote.type(page.title, { role: 'text area' });
return { title: page.title, slide: (await keynote.observe({ depth: 3 })).elements.length };
```

## What must happen (GOAT 1 parity)

| Step | Expected | v1 reference |
|---|---|---|
| First Keynote call | person-only card "Allow GOAT to use Keynote?" (Approve / Always allow this session / Decline); call refused app_needs_approval, nothing sent | ComputerUseLeases.ts grant handoff |
| Approve, call again | Keynote input lands in the background; screen.app answers within the cell | DesktopTargetHost.ts invoke |
| Always allow, new run | no card; admitted (thread log) | per-session grant |
| Decline | app_denied for the run | Deny |
| Second thread uses Keynote meanwhile | app_busy, nothing sent | ComputerUseAppLeases.ts |
| Jun moves the mouse during the run | inputs refused screen_paused; card "Paused, you used the screen"; Approve resumes | GOAT 2 difference (docs/parity/computer-use-approvals.md) |
| Stop the run | the call ends; another thread can take Keynote at once (lease released) | ComputerUseLeases.ts stop |
| Missing grant | needs_human "Allow GOAT 2 Computer Use (Dev) to control apps", macOS prompt, guide window beside System Settings (after the guide relay merges); the call goes on once allowed | DesktopCuaDriver.ts:816-833, MacPermissionHelper.ts |
| Screenshot | picture beside the value; refused while a password field is focused | AppImage obligation |

Record per step: pass/fail, the cell's result JSON (no secrets), and a screenshot of any card.
