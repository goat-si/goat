# Web react-effect burndown, wave 2 (apps/web/src/v1/seam)

## Goal
Lower the `react-effect-hooks` ratchet (`goat/react-effect-budget`, scripts/lib/ratchets.ts) by removing React effects
in `apps/web/src/v1/` that are not needed, with no justification comments added to dodge the count, no wrappers that
move an effect into an uncounted file, and 0 React Compiler bailouts.

## Baseline & Audit Evidence
- Baseline `origin/goat2` c7c64a0787a (2026-12-10): `react-effect-hooks` 157; 102 of them in `apps/web/src/v1/`.
- All 102 counted effects sit in `apps/web/src/v1/seam/`: the rest of `v1/` is verbatim GOAT 1 code that the ratchet
  skips (`isBudgetedFile`, scripts/lib/ratchet-source.ts) and `scripts/v1-lift.py --check` pins, so it was not edited.
- Audit of the 102 (read from code): most are real external sync and stay: host feeds and watches (`watch*`,
  `client.subscribe`, agent cursors), window/document listeners (keydown chords, outside-pointer, resize/scroll),
  module port installs (`installTimelineHost`, `installPalettePort`, `installTerminalHost`), fetches with
  cancellation (refs, vcs diffs, preview config, asset URLs), DOM measurement and attribute sync (TipTap editor,
  trigger menu anchor, virtual rows), external store writes on a prop change (right panel and side chat stores,
  sidebar scope), commit-time perf hooks and localStorage persistence of committed state.

## Decisions
Sixteen effects removed (lane, 2026-12-10):
- Unmount-only timer cleanups whose timer only resets this component's own copied flag (a state update after
  unmount is a no-op): AssistantCitationChip, CodexArtifactTemplateCard, SkillsMcpSettingsScreen.
- DeviceAuthModal: the close reset of the pairing code is settled during render; the unmount effect that set the
  dialog's own state is dropped (that state dies with the dialog).
- Prop-keyed resets settled during render with the previous key in state: useComposerTriggers (trigger key, and the
  highlight let go once its retry row or item list goes away), useThreadComposerState (side chat pastes on a thread
  switch, stash menu closing when the stash empties), ThreadFind (selection on a new focus request or thread),
  V1ThreadTimeline (fork / edit-from-here popovers and rollback dialog on a thread switch), ThreadSidebarList (a
  landed pin drop).
- useThreadComposerState history cursor: the ref is tagged with the scope it browses instead of reset by an effect;
  the draft-keyed reset repeated a check `stepPromptHistory` already makes (a cursor whose recalledText is not the
  current text is ignored). Behaviour change: editing away from a recalled entry and back to exactly that text, or
  leaving a scope and coming back to the same recalled text, resumes browsing instead of starting over.
- DeveloperSettingsScreen's 5 s uptime ticker reads a small clock through useSyncExternalStore.
- V1ChangesSurface's reconnect retry moved into `installReviewHost` (apps/web/src/v1/seam/state/review.ts), the
  module that owns the failed reads: it watches the installed client and retries after the notification
  (queueMicrotask). Test: apps/web/src/v1/seam/state/review.reconnect.test.ts (fails when the retry line is removed).
- The brief's 157 -> <=135 target needs 22 removals; 16 are real in this pool. The rest need an owner decision on
  honest `-- reason` justifications, or work outside `v1/seam`.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_part3-ts-react-effects-wave2 | Lane TS-Effects-2 | this slice | see READY report (2026-12-10) |

## Verification Proofs
See the READY report for the command output on the branch tip.

## Open Gaps
- 141 remain after this slice; the remaining `v1/seam` effects are external sync (audit above).
