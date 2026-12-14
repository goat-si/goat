# Desktop account return and offline mesh entry

## Goal and baseline

Reported on Windows during repeat sign-in. Browser success and the app waiting for another computer were perceived as a failed login. Base `ad596c798b6ecee3d46904360973b4831402485c`, implementation `b61631c3fc65`.

At the base, `crates/goat2-host-ws/src/account_oauth_handoff.rs:382-408,638-646` detached Pen completion and immediately announced success. The manual handler at 793-823 could return a previous account after refusal. `apps/desktop/src/app/deepLinks.ts:12` omitted Nightly for channel callbacks. Account sign-in uses a separate loopback route. The web client already watched focus, but `apps/web/src/auth/cloudAccountClient.ts:280,866-872` could discard a wake during another read or cooldown. `apps/web/src/auth/AccountMeshJoinPanel.tsx:478` disabled local entry during a retry.

The existing account offer can name an offline fleet or contain no members. Pen deliberately avoids founding a second fleet. `pen/internal/daemon/account_join.go:513-534,605-645` distinguishes a stopped join requiring reauthentication from a background retry. `pen/internal/daemon/account.go:1825-1857` invalidates prior flights, identity, credentials and workers without destroying membership. No inference of a particular user's device record or account state follows from the screen alone.

## Return and recovery matrix

Fixed denotes changed code. Handled includes existing behavior. Documented marks external limits. These are source and test observations, not certification on native desktops.

| Case | Status | Behavior and limits |
|---|---|---|
| Windows 10/11, minimized or hidden | Fixed | Restore, show, moveTop and focus without changing topmost state. The [Windows foreground policy](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setforegroundwindow) can refuse activation. A background app cannot grant itself foreground permission. |
| Windows user registration | Fixed | NSIS writes HKCU per shipped channel, quoting executable and %1 with a switch terminator. Runtime registration uses the same terminator, including the unpackaged entry point. Uninstall checks the owning executable. |
| Cold launch and second instance | Fixed | Scan arguments individually including quoted URLs and trailing switches. No whole-URI decoding. Own-scheme open, app/focus and bare oauth/callback reveal without page navigation. Payload-bearing integration callbacks keep their Settings flow. |
| macOS 15, 26, 27 | Handled | [Electron open-url](https://www.electronjs.org/docs/latest/api/app#event-open-url-macos) is installed before ready. Queued launch URLs survive cold start. CFBundleURLTypes names the build scheme. Request app focus then show and focus the window. No version-specific guarantee. |
| Side-by-side installations | Fixed | Stable, Nightly and Dev retain distinct schemes. Preview is accepted by the parser and registration helper, with no Preview distribution or expansion of trusted HTTP origins. |
| Linux X11, tarball | Fixed | Restore, show, focus. Existing launcher installs the wrapper and %U, refreshes desktop database and calls xdg-mime. Fallback refresh only updates matching MIME associations and quotes the executable. |
| Linux AppImage and deb | Documented | Existing desktop integration must associate x-scheme-handler with the right channel. AppImage refresh uses the outer executable. GOAT release scripts ship a tarball. Missing integrations still have the in-app wake path. |
| Wayland | Documented | [Activation tokens](https://wayland.app/protocols/xdg-activation-v1) depend on the launcher and compositor. No token fabrication or guaranteed focus. An attention prompt can replace foreground activation. |
| Chrome, Edge, private and separate profiles | Fixed | A nonce-authorized script attempts a constant return URL and leaves a visible bilingual link available. No reliance on [window.close](https://developer.mozilla.org/en-US/docs/Web/API/Window/close) or browser cookies for the desktop return. A policy can still deny external launches. |
| Loopback, VPN, proxy and firewall | Handled | The host binds IPv4 loopback only. Desktop uses the numeric endpoint. Localhost remains accepted for compatibility and can resolve to IPv6. No wildcard or remote callback. Use manual handoff if policy blocks loopback. See [RFC 8252](https://www.rfc-editor.org/rfc/rfc8252#section-7.3). |
| Pen latency, refusal, replay and logout | Fixed | Await the device flight under the generation fence. Distinguish active join, confirmed account and terminal failure. Never recover a failed manual handoff from an old account. A late start cannot reinsert a nonce after logout. A timeout is unconfirmed. No callback parameters are sent to the app. |
| Blocked deep link, focus and visibility | Fixed | Local sign_in_changed carries account or accountSignedOut. A logout generation invalidates late replies even in another anonymous window. Re-read authenticated status. A pending window requests trusted reveal IPC on confirmation, including when HTTP completion wins. Fallback polling remains. |
| Reinstall, same PC, second PC, offline member | Fixed | Explain browser verification separately from linking. Local entry remains available during refresh. Persist the local choice in browser storage. Explicit re-entry clears it. An empty membership offer needs fresh sign-in, so do not promise background work. |
| Disconnect versus sign-out | Handled | Pen cancels workers and clears local identity, challenges and login flights. The host clears handoffs. Sign-out preserves existing mesh membership. Never silently split a fleet or remove other devices. |

## Audit and verification

Read-only comparisons included GOAT 1 `98ff572b9c2` at `apps/desktop/src/app/DesktopClerk.ts:132-145,280-295` and `apps/desktop/src/electron/ElectronWindow.ts:295-339`. The extra native Windows workaround there is restricted to capture recovery. The desktop return here uses [Electron window APIs](https://www.electronjs.org/docs/latest/api/browser-window) and does not attach input threads. T3 `bf4a56c8cd` demonstrates wrapper registration. Openbot's integration notes, deep-link router and MCP redirect server separate loopback delivery from protocol handling. Parallel public documentation checks included [Windows command construction](https://github.com/electron/electron/blob/ef0697109f759a152baff3811df4e5975d733513/shell/browser/browser_win.cc#L83-L105), [AppImage integration](https://docs.appimage.org/reference/desktop-integration.html) and [device authorization](https://www.rfc-editor.org/rfc/rfc8628#section-3.5).

- RED on base with regression cases added. Host returned success after refusal and omitted the return link. Desktop rejected Nightly, crossed Linux channel launchers and lacked the installer key. Web disabled local entry, lost a wake, restored a signed-out account and dismissed a new sign-in on an old join.
- GREEN on the first implementation. Host OAuth tests 17 passed, desktop link and installer tests 56 passed, web auth tests 61 passed, Chromium account scenarios 2 passed. Desktop suite in an isolated home passed 1,975 with 6 platform skips after an initial run hit inherited allocator settings and timing failures. Contract generation, format and host-ws Clippy passed.
- Review follow-up reproduced a second window restoring an old account and a late start returning HTTP 200 after logout. The sign-out generation must invalidate both.
- NOT RUN: live provider login, native Windows, macOS and Linux installer and activation sessions. Local Windows cross-lint needs a Windows Rust target and cargo-xwin absent on the build Mac. Use the Windows workflow on the published branch. Final commit checks and evidence belong on the PR.
