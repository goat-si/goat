# Update volume diagnostics and swap leftovers

Base: `0bfafa18dbd9d4a37da038fcc9c8549a3804aeed`.

- Preserve EROFS from update writable checks and helper handoff as a localized read-only volume diagnostic; permission failures keep their existing diagnostic.
- Sweep stale updater swap siblings for the installed app, conservatively deferring when any staging helper is alive or an in-process staging claim exists. Visible previous backups are excluded.
- Red: the handoff test observed `updateDiagnostic77` instead of `updateInstallReadOnlyVolume`; the sibling test observed no removals with the sweep disabled.
- Verification: targeted desktop update tests, desktop typecheck, translation check and ratchets; see lane report for results.
- NOT RUN: packaged macOS DMG verification and cross-platform full CI (Linux lane).
- A repeat under concurrent machine load failed the existing helper relaunch deadline (44 passed, 1 failed); the preceding focused run passed all 45. Follow-up run is recorded in the lane report.
