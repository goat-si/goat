# Settings: tell this machine, a remote machine and all environments apart

## Goal

Someone editing Settings always knows which machine the page changes. This machine stays calm. Another machine is
unmistakable, also after scrolling, and one click returns to this machine. All environments has its own cue.
Owner request (JUN, 2026-12-22): a person changed another machine's settings by mistake and wondered why the main
machine did not react.

## Baseline & Audit Evidence

Baseline `8f169bb2952` (`goat2`, 2026-12-22).

- Observed (Playwright, demo host, three machines): General looks the same for this machine and for a remote one except
  for the name in the scope picker. The picker is inside the scrolled page, so it leaves the screen.
- Read: `resolveSettingsMachineScope` (`apps/web/src/settings/settingsScope.tsx:141`) already separates `environment`
  (local or remote), `all`, `loading` and `unavailable`. Only the sentence renders them (`:483`).
- Read: every Settings page renders inside one provider (`apps/web/src/settings/SettingsRouteContent.tsx:544`) and scrolls
  inside itself, so an element above the page there stays visible without `position: sticky`.
- Read: with nothing selected, Bots & Channels resolves to the pooled hub (`settingsScope.tsx:300`), which can be remote.
  Clearing the selection therefore does not always mean this machine.
- Read: all-environments host settings are written to online machines only (`scopedHostSettings.ts:133`).
- Read: device-only pages (`settingsScope.tsx:24`) always resolve to this machine, even while a remote one is selected.
- Read: `DESIGN.md` section 6.2 names a `SettingsScopeBar` that mounts automatically. No such component existed.

## Concepts compared

Three variants were generated from the real baseline screenshot and compared. They are not committed.

| Criterion | A: bar only | B: four-sided frame, bar, return button | C: tinted sheet |
|---|---|---|---|
| Visible after scrolling | Yes, top edge only | Yes, every edge and the top | Yes, but without a machine name |
| Names the machine and the way back | Yes | Yes | No |
| Controls stay neutral (`FE-COLOR-RESTRAINT-01`) | Yes | Yes, color is on the rim and the bar only | No, every card is tinted |
| One-sided accent (`FE-SIDE-ACCENT-01`) | None | None, full perimeter | None |
| Contrast work in 12 palette and mode pairs | Bar text | Bar text and rim | All text, borders and controls |
| Readable without color | Yes | Yes, icon, text and frame | No |

## Decisions

1. **Concept B** (lane). It is the only one that answers both "which machine" and "how do I get back" at any scroll position
   and leaves the settings cards neutral. A is kept as its bar. C fails the color rule and says nothing in grayscale.
2. **One mount point** (lane). A `SettingsScopeFrame` wraps the routed page inside the provider. The wrapper element is the same
   in every state, so changing machine never remounts the page.
3. **The frame follows the resolved scope** (lane), never the raw selection. This covers the hub default and device-only pages.
4. **Return names this machine explicitly** (lane): `selectMachine(localNodeId)`. Without a known local machine the button
   shows only where clearing the selection is certain to mean this machine (an older host).
5. **All environments** (lane) gets the same bar shape in neutral ink with the fleet glyph and the online count, and no frame.
   Neutral keeps amber meaning "not this machine" alone.
6. **An unavailable selection** (lane) uses the remote treatment, because it is not this machine and the older-host case hid the
   picker and so had no way back.
7. **Token exception** (owner request): `--signal-warning` was telemetry and badges only. `DESIGN.md` now also allows it
   for this frame and bar.

8. **Tabs that never follow the selected machine** (plan audit): General > Shortcuts, Memory & Storage > Archived, Security &
   System > Developer and About resolve to this machine in `resolveSettingsMachineScope`, so frame, bar and picker agree.
   Hiding the picker in the page alone was tried first and failed its test, because embedded pages render their own.
9. **Bots & Channels** (plan audit): while a chosen machine loads or can't be opened, the page no longer falls back to this
   machine's bots.
10. **Mixed pages** (plan audit): General, Notifications and Browser also hold rows saved on this device. The bar says so.

### Tokens

| Token | Light | Dark |
|---|---|---|
| `--settings-scope-remote-rim` | `--signal-warning` 78% | `--signal-warning` 60% |
| `--settings-scope-remote-surface` | `--signal-warning` 10% | `--signal-warning` 10% |

A 60% light rim is only 2.74:1 against the well, so the light value is higher. No animation, blur or shadow.

### Copy

New `settings.scope.*` keys in all nine languages: `editingRemote`, `onlineCount`, `returnToLocal`,
`returnToThisMachine`, `remoteMachine`, `appPreferencesLocal`.

## Surfaces

| Surface | Applies |
|---|---|
| Web and Desktop | Yes. Desktop renders the same web Settings. |
| React Native, iOS, Android | No change. They have their own scope filter for a few screens and do not use this component. |

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `feat/web-settings-remote-machine-visual-distinction` | this lane | web Settings, docs, tests | see the pull request |

## Verification Proofs

- Plan audit, two rounds (`gpt-6.1-terra`, high). Round 1 raised five P1 findings: four accepted, one accepted in part. Its P2,
  removing the inline picker, was declined because the picker is how a person changes machine. Round 2 raised one P1, fixed by
  decision 8, and one P2 left open below.
- Failing before the fix: the Bots & Channels fallback tests (2) and the Developer and About picker tests (2).
- `vitest` on Settings, providers, i18n, updates, skills, devices, general and paper: 207 files, 1554 tests passed.
- Diff review of `2d576862d66` (same reviewer): two P1, both fixed. The picker keeps a neutral border for a remote machine, and a
  keyboard return shows a focus ring on the frame. Of three P2, tab coverage through the real route was added. The picker sentence
  stays an open gap. A new write test was declined, because the save path is unchanged and
  `ProvidersMode.remoteScope.test.tsx` and `SettingsScope.pages.test.tsx` already assert the target machine.
- `e2e/settings-machine-scope.spec.ts`: 5 passed (light, dark, pages and tabs that do not follow the machine, keyboard return,
  Korean and narrow).
- Web typecheck, `check:i18n` (0 missing keys) and `check:frontend` passed. `check:ratchets` passed before decision 8 moved
  into the resolver.
- Contrast is computed from the shipped tokens in `settingsChrome.css.test.ts` for six palettes in both modes.
- One failure in `devicesSettingsPage.test.tsx` appeared in a full parallel run and did not repeat in three runs alone or in the
  later full run. Cause not established.
- NOT RUN: packaged desktop app, a live two-machine fleet, Windows and Linux, imported custom themes.

## Open Gaps

- Rows saved on this device are named by one note in the bar. Labelling each row is a separate change.
- The picker sentence "Applying settings across All environments" is unchanged. Writes reach online machines only, which the bar
  shows as a count.
- The native mobile apps have their own scope filter and got no equivalent cue.
