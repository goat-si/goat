# Lane goat2_mobile_settings_uiux

Owner request (2026-12-05): "iPhone 설정창 UI/UX 정리, $cxc-dev-design 원칙에 맞춰서". Scope: the GOAT 2 iPhone app's
Settings screens (`apps/mobile/src/features/settings/**` and the Settings root/route screens it links to). Behaviour and
data contracts stay; this lane changes information architecture, layout, copy and states. TS-only slices, light check
each, self-landed with `scripts/lane-merge.sh`.

## Audit setup

- Device: shared `GOAT Dev iPhone` (iPhone 16 Pro, iOS 26.0) on macbookpro2 (the lane machine, macbookair, has no Xcode).
- App: GOAT 2 Dev client `si.goat.goat2.mobile.dev` built from `origin/goat2` `91c95cc2e4` (Pen artifact
  `PEN_CHANNEL=dev`), DerivedData in `~/.cache/goat2/derived/goat2_mobile_settings_uiux`; JS from this lane's worktree
  through Metro and an SSH tunnel.
- Host: none paired. The audit covers the state a person sees before pairing (no machine, no cloud config, GOAT 2
  host mode) plus code reading for the paired states; paired-host captures are listed under NOT RUN.
- Navigation and scrolling were driven by an untracked dev-only harness loaded through `EXPO_OVERRIDE_METRO_CONFIG`
  (never committed).
- Capture matrix: every Settings page reachable from the root (13) × top/scrolled × light; root, Machines, Thread
  behavior and About in dark; root, Machines and Thread behavior at accessibility-extra-large text.
- Captures: `~/.cache/goat2/audits/goat2_mobile_settings_uiux/{before,after}/<page>__<state>__<theme>.png` on macbookair.

## GOAT 1 comparison

GOAT 2's Settings root is GOAT 1's (`apps/mobile/src/features/settings/SettingsRouteScreen.tsx` at v1 `origin/dev`
`905c3e48af9`) with GOAT 2 host mode hiding rows (`SettingsRouteScreen.logic.ts`): the Clerk account row, Hub devices,
the GOAT Connect coming-soon row, Scheduled tasks and the whole Server settings section (Memory, Provider accounts, New
threads, Source control, Agent behavior, Maintenance; v1 `SettingsRouteScreen.tsx:327-346`). Those are owner decisions
("forbidden phone Server settings"), not losses to restore. Everything this ledger lists as copy or i18n debt is GOAT 1
code carried over unchanged (v1 lines cited per row).

## Gap ledger

Severity: S1 blocks a task or fails WCAG A/AA, S2 misleads or dead-ends, S3 polish that slows a person down, S4 minor.
Verifier types: screen test (vitest + jsdom, what a person sees and can press), capture (view the named after capture
and answer the written question), measure (harness `measureInWindow`).

| V-id | Where | Finding | Sev | Verifier · pass rule | Verdict |
|---|---|---|---|---|---|
| V-1 | Root, Connections | The row is "Environments" (v1 `SettingsRouteScreen.tsx:143`), but GOAT 2 says machines everywhere else: home "Pair machine", account menu "Machines & Pairing", the pairing page "Pair a machine", desktop "Settings → Machines". | S2 | screen test: root shows "Machines", no "Environments" | fix, slice A |
| V-2 | Root, Connections | With nothing paired the row's value is a bare "0"; VoiceOver reads "Environments, 0". | S3 | screen test: value "None" at 0 machines, the count at ≥ 1 | fix, slice A |
| V-3 | Root | Section titles Interface, Automations, Projects & threads, App and the rows Microphone, GOAT Bot, Decision inbox, Overview, Organization, Thread behavior, Follow-ups, Archived Threads, About GOAT skip `gt()` (v1 `:291-348`), so Korean shows English. | S2 | screen test in Korean: every root title and row label is the Korean catalog string; catalogs test green | fix, slice A |
| V-4 | Root | "Archived Threads" is Title Case while every other row and its own page title use sentence case; "About GOAT" opens a page titled "About GOAT 2". | S3 | screen test: "Archived threads", "About GOAT 2" | fix, slice A |
| V-5 | Root → Organization | "Organization" names a page whose only setting is "Project grouping"; the row does not say what it changes. | S3 | screen test: row "Project grouping"; capture: page title matches | fix, slice A |
| V-6 | Root, Automations | In GOAT 2 host mode without bot support the Automations section holds only Decision inbox. | S4 | — | keep (shows GOAT Bot once the paired machine supports it); owner may regroup |
| V-7 | Machines page, nothing paired | The page shows a lone "Connect hub" row and an "Advanced · Add another server" row: no sentence says nothing is paired or what pairing gives, and "hub"/"server" are GOAT 1 words (v1 `SettingsEnvironmentsRouteScreen.tsx:189`, `:247`). | S2 | screen test: empty state names the state and offers one "Pair a machine" action; no "hub"/"server" | fix, slice B |
| V-8 | Machines page | Entry labels do not match the pages they open: "Connect hub" opens "Pair a machine", "Change hub" opens "Change machine", "Add another server" opens "Pair another machine" (`connectHubIntent.ts:21-30`). Page title is "Environments"; the header button says "Add environment"; refresh says "Refresh cloud environments". | S2 | screen test: labels equal the destination titles; title "Machines" | fix, slice B |
| V-9 | Notifications (no cloud config) | Footer "GOAT Connect · Unavailable. Connect with Tailscale for now." (v1 `SettingsNotificationsRouteScreen.tsx:69`) names an unshipped product on a page about alerts and gives no action there. | S2 | screen test: no GOAT Connect text on Notifications | fix, slice C |
| V-10 | Notifications › GOAT Bot | "Show alerts from paired computers" while pairing surfaces say machines. | S4 | — | keep: every GOAT Bot surface says computer ("Computers", "The computer where GOAT Bot answers"); changing one subtitle would split that vocabulary |
| V-11 | GOAT Bot page, unsupported | "Update a connected server to choose where GOAT Bot runs." (v1 `SettingsGoatBotRouteScreen.tsx:52`) also shows when nothing is paired, so it asks a person to update a server they do not have. | S2 | screen test: no machine → "Pair a machine to choose where GOAT Bot runs."; paired but unsupported → update sentence with "machine" | fix, slice C |
| V-12 | About | "Client Storage" (Title Case, internal word, v1 `SettingsAboutRouteScreen.tsx:127`) and the About rows skip `gt()`. | S3 | screen test: "Storage on this device", Korean strings | fix, slice C |
| V-13 | Thread behavior › Legacy | "Opt into retired interfaces kept for compatibility." (v1 `SettingsThreadsRouteScreen.tsx:292`) describes our history; the person needs what the switch does. | S3 | — | resolved upstream: `6fb7f175b` (goat2_plan_off_snapshot_off) hides the Legacy section while `PLAN_MODE_ENABLED` is off |
| V-14 | Thread behavior + GOAT Bot | The same "Show GOAT Bot threads" switch appears on both pages. | S4 | — | keep: added on purpose to GOAT Bot by `73d05d535` (S2j) with a comment naming the shared preference |
| V-15 | Microphone, nothing paired | Footer "Choosing an environment sends this device's recordings there…" (v1 `VoiceEnvironmentSettings.tsx:74`) shows when no machine is listed to choose. | S3 | screen test: footer only when a machine choice is listed, with "machine" wording | fix, slice D |
| V-16 | Microphone, Preferred order | "Headsets and USB microphones not li…" is cut at default text size. | S4 | capture: full subtitle visible at default size | fix, slice D |
| V-17 | Decision inbox | "Connect or select an environment to view decisions." has no action and says environment; the intro "Answer them from web or desktop." is stale (phones answer in the Inbox tab); the filter button shows with nothing to filter. | S2 | screen test: nothing paired → one sentence + "Pair a machine" (opens Pair a machine); paired but none chosen → "Choose a machine in the filter above…"; intro points to the Inbox tab | fix, slice E (goat2_decision_free_text confirmed no overlap and released it) |
| V-17b | Decision inbox | The shared `Button` measures 42 pt tall (HIG 44, WCAG 2.2 AA 24 met). | S4 | — | owner: shared component outside Settings |
| V-18 | All lists at accessibility-extra-large | Row glyphs stay at their default size while text scales (shared `ListRowLayout`). | S4 | — | owner: shared component outside Settings |
| V-19 | All rows | Touch targets: Settings rows 49 pt, choice rows 49-50 pt, switches native. | — | measure: ≥ 44 pt | pass (no change) |
| V-20 | Root, Machines, Thread behavior, About in dark | No contrast or color-only state found; controls stay neutral. | — | capture | pass (no change) |
| V-21 | Pages the root opens | Thread behavior, Follow-ups, Keyboard and Decision inbox render English in Korean (no `gt()`; Follow-ups and Keyboard titles come from static Stack options). | S2 | screen test in Korean: Korean title, no catalog miss, no English left | fix, slice F. Still English after F: Microphone body, Appearance internals, Archived threads, the GOAT Bot page (bot lanes own it) and the v1-only auto-settle rows |
| V-22 | Settings root, iOS large title | "Settings" stays English in Korean (`features/workspace/WorkspaceRootScreen.tsx:76`, `:252`, workspace shell). | S3 | — | owner/shell lane: outside Settings |

## Slices

- A: root list (V-1 to V-5).
- B: Machines page (V-7, V-8).
- C: Notifications, GOAT Bot fallback, About (V-9 to V-12).
- D: Thread behavior and Microphone copy (V-13, V-15, V-16).
- E: Decision inbox states and copy (V-17).
- F: Thread behavior, Follow-ups, Keyboard and Decision inbox translated (V-21).

## Progress

- A landed `857b31dc47d` (light check APPROVE `c389decda`, 2 Korean P2 fixed).
- B-E landed `ceabb0bedb1` (B P1: header + opened Change machine, fixed `c561c48248`; round 2 APPROVE B/C/D/E at
  `cf7e95542b`; 3 P2 fixed before landing).
- F: this squash.
- Landing ran `scripts/lane-merge.sh` from a scratch checkout on macbookpro2: on macbookair `scripts/disk-preflight.sh`
  refuses every run because `dev-machine-check.sh` requires kache as cargo's rustc-wrapper there (owner config, AGENTS.md
  section 7), even for a TS-only merge.
- Red-first logs: `~/.cache/goat2/audits/goat2_mobile_settings_uiux/evidence/slice*-red.txt`; captures in `before/` and
  `after/` beside them (macbookair).
