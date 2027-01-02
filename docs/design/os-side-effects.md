# OS side effects: GOAT never surprises the person at the OS level

Rule set of record for GOAT 2 (lane R, 2026-12-07). It lists every rule of the kind "GOAT must not cause an OS-level
surprise", where each can be broken, its state at `48779df28a` (the lane's base on `goat2`), how it is enforced, and
the owner exceptions. Enforcement lives in `scripts/lib/os-side-effects.ts` (the `os-side-effect-apis` ratchet) and its
allowlist `scripts/lib/os-side-effect-allowlist.ts`; open violations are backlog items linked below.

## Why

On 2026-12-07 Windows Terminal windows popped on a Windows machine and a TCC prompt blocked a Mac after an update.
A prompt, window, focus change, sound or dialog that the person did not cause right then is a bug: it interrupts work,
it teaches people to click "Allow" without reading, and on an unattended machine (a lane Mac, a fleet node) it blocks
work until someone walks over.

## The rule

GOAT (the app, the host, Pen, every helper, and every child GOAT starts for its own bookkeeping) causes an OS-level
prompt, window, focus change, sound or system state change only as the direct result of something the person just did
in GOAT (a click, a typed command, a setting they turned on), or of an agent tool call the person allowed (computer use,
browser, device). Background work (startup, polling, updates, sync, discovery, health checks) reads state with
non-prompting APIs and degrades quietly when access is missing; the UI then offers the action that asks.

Other lanes own three instances: lane W (Windows console windows, `CREATE_NO_WINDOW` and spawn ratchets, branch
`goat2_win_no_window_pc1`), lane M (macOS TCC identity across updates for host and helpers on external volumes, branch
`goat2_mac_tcc_external_volume`) and lane P (Windows provider and runtime detection). They are listed here for
completeness only.

## Rules

State: **OK** (holds in source), **FIXED** (fixed by this lane), **OPEN** (known violation, backlog item), **RISK** (can
break; not shown to), **OWNED** (another lane). "Ratchet" means a pattern in `os-side-effect-apis`: a new call site
fails `pnpm check:ratchets` until its allowlist entry names the rule and why it is person-initiated.

Status 2027-01-02: two sources named below are gone since that base, the Node forge helper (`apps/forge-helper`, #5188) and
the Go Pen node (`pen/internal`, #7588; Pen is now `crates/goat2-pen-*`).

| ID | Rule | Where it can break (`path:line` at `48779df28a`) | State | Enforcement |
|---|---|---|---|---|
| OS-TCC | No prompting TCC API (Screen Recording, Accessibility, Automation/AppleEvents, Microphone, Camera, Bluetooth, Speech) outside a person-initiated action; background code uses preflight reads (`CGPreflightScreenCaptureAccess`, `AXIsProcessTrusted`, `getMediaAccessStatus`, `AEDeterminePermissionToAutomateTarget(..., askUserIfNeeded=false)`). | CUA helper requests only with `prompt=true` from the Settings button (`apps/desktop/native/computer-use-helper/main.swift:454-459`); host readiness is preflight-only (`crates/goat2-host-core/src/cua/desktop_apps.rs:1558`); Automation preflight is non-prompting (`crates/goat2-host-cua/src/cua/permissions.rs:1183`); media asks follow the person's page-permission choice (`apps/desktop/src/preview/BrowserPermissions.ts:457`); the camera prompt for a USB iPhone or iPad (iOS and iPadOS 17 to 26) comes from the capture tool the host starts when someone opens that device's live video, and pages in GOAT's own windows cannot open the camera (`apps/desktop/src/security/appWindowPermissions.ts`); SnapShot's JXA runs on the person's shortcut (`apps/desktop/src/snapShot/macContext.ts:442`). The CUA human-input watcher made a listen-only event tap with every agent session; such a tap makes macOS ask for Input Monitoring even when it watches only the pointer (measured, [macos-first-run-update.md](./macos-first-run-update.md) finding 6), so it is now made only after `CGPreflightListenEventAccess` says yes and the pointer is polled otherwise (`apps/desktop/native/computer-use-helper/HumanInput.swift` `InputListening`). Identity across updates: lane M. | OK; FIXED (human-input tap); OWNED (M) | Ratchet (prompting APIs, `osascript`, `getUserMedia`) |
| OS-FOLDERS | No background enumeration, watch or read of TCC-protected folders (`~/Desktop`, `~/Documents`, `~/Downloads`, iCloud Drive, removable and network volumes) unless the person chose that path. | dev import (`crates/goat2-host-core/src/dev_import.rs:464`), memory watcher (`crates/goat2-host-memory/src/memory/service.rs:796`) read paths the person configured; the full provenance of every watched path is not traced. Sweeps and start-up scans over saved threads and projects ask `background_may_read` first, so an external volume macOS has not allowed is left alone (`crates/goat2-engine-api/src/external_volume.rs`, 2026-12-29). | FIXED (the known sweeps, on external volumes); RISK (the rest) | Unit tests per caller; manual check: fresh macOS user, GOAT started with no projects, no Files and Folders prompt. |
| OS-LOCALNET | Multicast, broadcast or LAN-address traffic only after the person enabled a LAN feature; the app bundle carries `NSLocalNetworkUsageDescription`. | The host's own mDNS sweep is removed (one implementation, Pen's; pen-lan-off slice 2). Pen's mDNS (`pen/internal/mdns/discovery.go:610`) runs only with its listener, which is off until the person turns on Settings › Machines › Connections on this network (or an Add a machine dialog holds it open), and never on Windows; `scripts/build-dev-app.sh:946` writes the usage string. | FIXED ([pen-lan-off](pen-lan-off.md) slice 2b; owner decision in DECISIONS.md 2026-12-07) | Ratchet (`join_multicast`, `ListenMulticastUDP`, `224.0.0.251`) |
| OS-KEYCHAIN | No Keychain read of another app's item, and no `/usr/bin/security` call, outside a person-initiated action. | The retired Node Cursor probe read Cursor's item; GOAT no longer has a Cursor driver. | Retired with the Node engine helper | Ratchet (`/usr/bin/security`, `find-*-password`, `SecItemCopyMatching`, `keyring::Entry`, `safeStorage`, `keytar`) |
| OS-LISTEN | Listeners bind loopback. A non-loopback TCP listen or wildcard UDP bind (macOS app firewall, Windows Defender Firewall prompt) needs a person-enabled feature; bound-only guard sockets never `listen()`. | Host listens on `127.0.0.1` behind bound-only guards (`crates/goat2-host-kit/src/net.rs:40-86`); DirectCDP’s SOCKS proxy listens on loopback (`crates/goat2-host-screen/src/direct_cdp/socks.rs`), as does OpenCode (`--hostname=127.0.0.1`); Pen's direct listener: off by default (`GOAT2_PEN_DIRECT` unset), on only while the person's setting or an Add a machine lease asks (`direct.set`), never beyond loopback on Windows; migration keeps it on only for a relayless machine that others reach directly, and Settings says why. | FIXED ([pen-lan-off](pen-lan-off.md) slice 2b) | Ratchet (`Ipv4Addr::UNSPECIFIED`, wildcard literals, every Go `net.Listen*`) |
| OS-FOCUS | Helpers show no Dock or taskbar icon and never take focus: `LSUIElement` / accessory policy, `showInactive` for windows that open without a click, no `app.focus({steal:true})`, no `activateIgnoringOtherApps` from background code. | CUA helper is `LSUIElement` with non-activating panels (`apps/desktop/native/computer-use-helper/Info.plist:27`); a window that opens without a click uses `showInactive` (the first window after a background update relaunch, `apps/desktop/src/main.ts:956`; the permission guide, `apps/desktop/src/permissions/MacPermissionHelper.ts:335`); the passkey helper activates (`apps/desktop/native/passkey-helper/main.swift:185`). | OK; OPEN (passkey, [P2](../backlog/P2.md)) | Ratchet (`steal: true`, `activateIgnoringOtherApps`, `NSApp.activate`, `dock.show/bounce`, `moveTop`, `.regular` policy) |
| OS-CONSOLE | No console window from a background spawn on Windows. | Every Windows spawn. | OWNED (W) | Lane W's spawn ratchets |
| OS-LAUNCH | No browser, Finder/Explorer or other app opens without a person gesture or an allowed agent tool call; never hand the shell a file type that may have no handler. | Main window redirects opened the default browser (`apps/desktop/src/main.ts:928`); `window.open` and `will-navigate` still open it without a verified gesture, and a previewed document's frame may call `window.open` (`allow-popups`, `apps/web/src/components/files/BrowserDocumentFrame.tsx:143`); `shell.openPath` for open-in-editor (`apps/desktop/src/shell/externalLauncher.ts:924`). | FIXED (redirects); OPEN (gesture, unknown types, [P2](../backlog/P2.md)) | Ratchet (`openExternal`, `openPath`, `open`/`xdg-open`/`explorer`, `ShellExecute`, Go `exec.Command("open"…)`); unit test `apps/desktop/src/window/rendererNavigation.test.ts` |
| OS-ELEVATE | No UAC, `sudo`, `pkexec`, polkit or administrator-password prompt from GOAT; per-user installs; `systemctl --user` only. | Pen service operations use `--user` (`pen/internal/cli/service.go:233`); no elevation call in production source. Windows manifests and installer level are not checked here. | OK (source); manifests unverified | Ratchet (`runas`, `-Verb RunAs`, `requireAdministrator`, `pkexec`, `"sudo"`, `SMJobBless`) |
| OS-QUARANTINE | Binaries GOAT downloads and runs never raise Gatekeeper or SmartScreen dialogs. | Browser download checks a pinned SHA-256 (`crates/goat2-host-assets/src/html_render/browser_install.rs:364-387`); the macOS update clears quarantine (`apps/desktop/src/updates/applyVerifiedUpdate.ts:105`). | RISK | Manual check on a clean macOS and Windows install. |
| OS-DEVTOOLS | No background call to a macOS developer-tool shim (`/usr/bin/git`, `xcrun`, `python3`) when the Command Line Tools are missing. | Rust `Command::new("git")` at `crates/goat2-host-checkpoint/src/checkpoint/git.rs:253` and others. | OPEN ([P2](../backlog/P2.md)) | Ratchet (explicit shim paths and `xcrun`; bare `git` is left to the backlog fix) |
| OS-CREDS | Background git and ssh never pop a credential window (`GIT_TERMINAL_PROMPT=0`, `GCM_INTERACTIVE=never`, empty `GIT_ASKPASS`/`SSH_ASKPASS`, `SSH_ASKPASS_REQUIRE=never`, `BatchMode=yes`). | Clone, worktree and isolated fetch set all five (`crates/goat2-host-projects/src/projects/clone.rs:25`); fleet ssh sets `BatchMode` (`crates/goat2-host-service/src/service/fleet_updater.rs:2768`); forge-helper fetch sets none (`apps/forge-helper/src/host/process.ts:15`). | OPEN ([P2](../backlog/P2.md)) | Existing env test `clone.rs:2295`; backlog fix adds the forge-helper one. |
| OS-NOTIFY | System notifications only for events the person turned on, never for the thread in front of them; no `notify-send` from helpers. | Thread and bot banners (`apps/web/src/notifications/coordinator.ts:262-336`); disk pressure (`apps/web/src/components/DiskPressureNotificationCoordinator.tsx:106`); tray stop failure (`apps/desktop/src/main.ts:789`). Bot banners follow the bot alert setting even when the thread mode is off: a GOAT 1 rule kept on purpose (owner exception 1). | OK | Ratchet (`new Notification`, `notify-send`, `UNUserNotificationCenter`) |
| OS-SOUND | Sounds come only from the person's sound setting, from the UI process; system banners are silent. | Bot banners played the OS default sound in every mode (`apps/web/src/notifications/coordinator.ts:329`); they are now silent and bot alerts play GOAT's own sound under the person's sound mode, like thread alerts. | FIXED | Tests in `apps/web/src/notifications.test.ts` ("bots alert with v1's bot rules", "bot alerts play GOAT's own sound ..."); ratchet (`new Audio`, `afplay`, `NSSound`, `shell.beep`) |
| OS-SLEEP | Every sleep assertion has an owner and is released when its reason ends, on quit and on crash. | Host keep-awake: only with the person's setting, bound to the host pid, 60 s grace (`crates/goat2-host-kit/src/keep_awake.rs:214`); desktop CUA holds are ref-counted (`apps/desktop/src/app/DesktopPowerGuard.ts`). | OK | Ratchet (`powerSaveBlocker`, `caffeinate`, `IOPMAssertionCreate`, `SetThreadExecutionState`, `systemd-inhibit`); tests in `keep_awake.rs` |
| OS-BACKGROUND | LaunchAgents, login items, scheduled tasks and systemd user units ("Background Items Added" on macOS 13+) are written only by an explicit install action. | Host service install is an explicit command (`crates/goat2-host-service/src/service/launchd.rs:653`); `goat2-pen up/login` install one by default (`pen/internal/cli/up.go:145-150`); the host edits only the program of that existing Pen job or unit when the node it runs is behind the bundled goat2-pen, and restarts it (`crates/goat2-host-mesh/src/pen_node.rs` refresh_service), never adding one. | OPEN (CLI only, [P3](../backlog/P3.md)) | Ratchet (`LaunchAgents`, `SMAppService`, `setLoginItemSettings`) |
| OS-CLIPBOARD | No clipboard write without a person's action or an allowed agent tool call. | Context menus and snapshot copy (`apps/desktop/src/window/guestContextMenu.ts:74`, `apps/desktop/src/main.ts:353`). Web copy buttons rely on the browser's user-activation rule. | OK | Ratchet outside `apps/web` (`clipboard.write*`, `NSPasteboard`, `pbcopy`, `arboard`) |

## Observed on machines (2026-12-07, Nightly 20261207.2)

- This Mac Studio: `goat2-pen` listens on `*:47021`, `goat2-host` holds UDP `*:5353`, every other GOAT listener is on
  `127.0.0.1`. The application firewall is off here, so nothing prompted.
- DESKTOP-7ITA50E (read-only PowerShell probe through a GOAT task): `goat2-host` listens on `127.0.0.1` only, `goat2-pen`
  on `[::]:47021`; Windows Defender Firewall holds inbound Block rules for `goat2-pen.exe` (4 pairs) and `goat2-host.exe`
  (5 pairs) plus one Allow pair each, NotifyOnListen on in all three profiles. Each Block pair is one dismissed prompt,
  so the prompt came back repeatedly (most likely once per install path, since Windows keys these rules by program path).
- NOT RUN: Linux desktop checks (polkit, keyring, notifications) on lidge or cc-*; clean-machine Gatekeeper and
  SmartScreen checks; a fresh-user macOS TCC sweep.

## Owner exceptions

1. Bot alerts keep GOAT 1's rule (`apps/web/src/components/goatBot/GoatBotAttentionNotifier.tsx:35-41` at origin/dev):
   a bot's needs-you banner shows under the bot alert setting even when thread notifications are off. The banner is
   now silent; GOAT's own sound plays only when the sound mode is on (v1 let the OS play its default sound).
2. Agent tool calls the person allowed (computer use, browser, device) may open apps, take focus and send AppleEvents:
   that is the tool's purpose. The CUA denylist keeps credential and elevation prompts out of reach
   (`crates/goat2-host-cua/src/cua/manifest.rs:319-362`).
3. Explicit operator commands (`goat2-pen relay serve`, `goat2-host service install`, `goat2-pen dashboard`) may listen,
   install or open what they say they do.

## How to add a call site

Run `pnpm check:ratchets`. If `os-side-effect-apis` fails, either move the call behind a person's action, or add (or
raise) the file's entry in `scripts/lib/os-side-effect-allowlist.ts` with the rule and the action that leads to it. A
known violation is written as `OPEN (<backlog item>)` so it stays visible. Caps only go down.

The scan is text-based: a call through an alias (`import { shell as s }`) or a function passed by reference is not
seen, string literals that name an API count, and the cap is per file, so swapping one allowed call for another in the
same file passes. Reviews of listed files still read the call sites.

## Research

Aside (opencodex/anthropic/claude-opus-5-5, 2026-12-07, read-only web research on this Mac; four sessions) on how
mature tools avoid these prompts. The full answers with 104 source links are kept outside the repo in the owner's
research corpus. What this rule set took from them:

- Firewall prompts follow a non-loopback listen, even a brief port probe, and Windows keys its rules by program path, so
  each update path asks again; tools bind loopback by default and make network-wide listening opt-in (Vite, VS Code,
  Go and Node guidance). Drives OS-LISTEN and the pen-lan-off decision.
- Local Network privacy (macOS 15+) triggers on the first LAN or multicast send, judged against the responsible app;
  discovery starts only when the person opens a LAN feature (Apple TN3179; VS Code, Docker, Zed issues). OS-LOCALNET.
- Read TCC state with preflight-only APIs and prompt only from a person's action (`CGPreflightScreenCaptureAccess`,
  `AXIsProcessTrusted`, Electron `getMediaAccessStatus`). OS-TCC.
- `/usr/bin/security` on another app's Keychain item always prompts; ad-hoc signatures re-prompt on every update
  (Electron safeStorage, VS Code keytar issues). OS-KEYCHAIN.
- `/usr/bin/git` and `python3` without the Command Line Tools open the installer dialog; check `xcode-select -p` first and
  remember the answer (VS Code #163569). OS-DEVTOOLS.
- Linux: Electron 42+ can raise a keyring unlock prompt at startup even without safeStorage use; offer a backend choice.
  A RISK for OS-KEYCHAIN on Linux, not yet checked on a Linux desktop.
- Register login items only after an opt-in and use SMAppService; macOS 13+ shows "Background Items Added". OS-BACKGROUND.
