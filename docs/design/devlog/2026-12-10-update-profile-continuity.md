# Preserve chat state across skipped updates

Base revision `def37a42ed3c1632db5c97104cb2d8b177e4a346`. The host lifecycle and release-order contract are recorded in `2026-12-10-host-update-compatibility.md`.

[Decision Log]

- Purpose and intent: keep the selected working folders and unsent chat contents when the app replaces its renderer, and detect incompatible readers before publishing.
- Existing implementation and constraints: per-thread JSONL is authoritative. The main composer writes locally on each edit. Side chat text, prepared files and local draft working-folder choices previously lived only in renderer memory.
- Alternatives considered: a separate update-only profile backup, a second composer persistence mechanism, and using the existing stores plus real release-tag fixtures.
- Selected approach: use the existing bounded composer store for main and side chat drafts, save the local draft checkout and roots with its project identity, and gate publication on forward reads from earlier releases.
- Rationale: local drafts survive a renderer restart without writing UI data into the host's chat log. Validating the project ID and primary folder avoids applying a saved path grant to a replacement checkout. While transient attachments, IME or queued edits exist, a live update waits rather than transferring incomplete data.
- Benefits, tradeoffs and effects: a verified update can freeze input only after each trusted workspace renderer answers that its drafts are durable. A timeout or refusal cancels the handoff and releases other windows. Storage remains scoped to the user's existing channel profile. Existing releases cannot recover data they never persisted.

## Regression evidence

- The selected ancestral Nightlies were `20261210.2`, `20261209.3`, `20261208.1` and the supported floor `20261204.1`. All four isolated profiles passed the candidate host's WebSocket replay, original data prefix and tagged renderer writer round-trip tests. Tags currently share an immutable frozen chat specimen. This tests a defined supported format at those releases.
- The focused draft suite passed 28 tests. Chromium exercised a renderer reload with an unsent Korean draft and additional working folder, and independently verified update deferral during an IME composition and after staging an image.
- Native-main draft barrier tests exercised multiple windows, repeated checks, refusal with unpersisted data, and restoration of the original input state on cancellation.
- NOT RUN: installation of a signed historic release, live provider API requests, and production release publication.
- The complete Chromium integration run passed all 10 scenarios for restart UX in dark/light themes, draft attachments, project selection and reload. The release gate also checks that the current UI store reopens the same thread that the tagged UI store selected.
- The rebuilt macOS development Electron application started twice against the same isolated profile. Both runs verified host PID and compatibility epoch, durable unsent text, renderer restart readiness and the default install-on-quit policy. The user's original development window was left open.
