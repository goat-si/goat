# Keep active chats through a compatible desktop update

Base revision `def37a42ed3c1632db5c97104cb2d8b177e4a346`. The desktop updater, the host lifecycle endpoints and the renderer draft guard participate in the handoff. The release compatibility matrix is in [the release guide](../../RELEASE.md).

[Decision Log]

- Purpose and intent — Existing users should be able to leave a coding run active while replacing the UI. A normal quit should leave the application closed.
- Constraints — The Electron updater already validates the release, stages the archive and checks the sealed tree again on handoff. The Rust host owns the running agents. A host must explicitly release its lifecycle dependency on the old UI before its stdin closes. Different installer formats provide different access to the verified target.
- Alternatives considered — A version-number gap alone gives no information about protocol, data or helper compatibility. Forcing a normal host stop would interrupt a running conversation.
- Selected approach — Reuse background download, pre-staging and the existing installer. The initial install policy is install on quit. Existing saved policies still apply. A verified ready bundle exposes a direct restart action in the sidebar. The updater proves compatibility for the staged version and current host, and checks the identity again before releasing the host. The helper only waits for the desktop process in this mode.
- Rationale — The live process continues serving the same channel profile. Confirmation that the new UI mounted, and host replacement after it becomes idle, remain separate milestones.
- Benefits and tradeoffs — The macOS app bundle and unpacked Linux tarball expose signed target metadata. Windows installers, AppImages, missing metadata and different compatibility epochs wait for idle work before an interactive update. A trusted window with non-durable state can defer a restart. Explicit force remains a separate action.

## Operational details

The desktop state machine calls the host proof only for an interactive restart. A compatible host keeps admitting work. Guarded cold installs of an app-owned host wait for the lifecycle endpoint's atomic idle-stop decision after the helper is ready. A refusal cancels the waiting helper. A service-owned host is only queried; Windows leaves a still-running host in the install folder alone. When a user quits to keep their host running, the pending install waits for a later restart. An ordinary install on quit leaves the newly installed application closed. A saved restart-when-idle preference retains the previous behavior.

## Verification

- The desktop tests drive a signed update from 1.0.0 directly to 1.2.0 with two active chats, a compatible target, incompatible target, changed host generation, refused release, and work admitted after staging. They check the helper arguments, cancellation marker, restart count and install-on-quit activation mode. The process and installer are test doubles.
- The sidebar test exercises the direct restart action for a pre-staged update. Unstaged offers still open the updates dialog.
- The updater tests passed 256 cases with five platform-specific skips on macOS. The two focused web suites passed 16 tests. Desktop and web type checks passed. All nine UI catalogs passed validation.
- NOT RUN: installation of a published signed candidate on Windows and Linux.
