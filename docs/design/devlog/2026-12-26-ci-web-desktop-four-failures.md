# Web & Desktop and Web browser failures on the release base

- Date: 2026-12-26. Base: `82d78a06ff93`, where `Web & Desktop` of `lane=full` failed. All four were reproduced there first.

| Failing test | Root cause | Fix |
|---|---|---|
| `failedMarks.test.tsx` | #7472 moved `start_failed_hold` to `crates/goat2-host-ports/src/core/engine_start.rs`. | The test reads the new file. Its assertions are unchanged. |
| `deltaOta.test.ts`, built-in ML-DSA-65 key | #7444 committed the release key and embedded it in the host only. Desktop still had `null`. | `deltaManifest.ts` carries the committed key. |
| `desktopHolds.test.tsx`, `PreviewSessionIntegration.test.tsx` | #7418 stopped background transcript watches. See below. | One product fix, and fixtures that say which threads are on screen. |
| `bootBundle.test.ts`, 206,037 of 200,000 bytes | 37 bytes were free before #7415 (+5,485) and #7418 (+1,587). #7437 made the chunk 904 bytes smaller. | The idle memory reclaimer loads with the subsystems: 197,725 bytes. The budget is unchanged. |

The `Web browser` job of the same run failed in two more files, fixed here too:

| Failing test | Root cause | Fix |
|---|---|---|
| `BrowserPreviewCard.browser.test.tsx` | Its harness has a placeholder for the timeline, so nothing subscribed to the thread once #7418 ended background watches. The host reports tab owners only to subscribers. | The harness subscribes, as the timeline of the thread on screen does. |
| `ComposerPrimaryActionPolish.browser.test.tsx` | #7306 moved the pinned bot tile to `--radius-row` (12px, `DESIGN.md` 2.3). The test still expected 14px. | It expects 12px, like `cornerSurfaces.browser.test.tsx`. |

## Emergency stop while a background run is unwatched

The host sends a thread's cursor and calls only to that thread's subscribers (`goat2-host-ws/src/ws/thread_feed.rs`). With no
background watches, a run that is not on screen reports neither. #7418 also made `hasUnwatchedRun` answer false, so
Cmd/Ctrl+. and Cmd/Ctrl+Shift+Escape in the app did nothing while such a run controlled the desktop. Its tests sent the client a cursor that
no host would send. `hasUnwatchedRun` again answers true for a local run nobody watches, as it did past the old limit of eight.

- The cost: both chords stop computer use whenever a background run is active, also when that run uses no screen. Bare Escape is not affected.
- Background watches stay off. The preview cards of an app that a background thread controls stay hidden until its thread is opened, as #7418 decided.

## ML-DSA-65 on Desktop

With the key built in, a stable app refuses a delta manifest without a valid ML-DSA-65 signature, and a nightly app checks one that is present.
Electron 45.7.0 loads the key, verifies a signature with its context and refuses a wrong context. Delta tests use a key of
their own or none, because only the release holds the private half. A new test covers the refusal with the built-in key.

## Idle memory reclaimer

`installSubsystems` creates it before any window exists, so every window is still attached and no page can send to it earlier.
