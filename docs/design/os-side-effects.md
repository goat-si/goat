# OS side effects: GOAT never surprises the person at the OS level

Status: plan and draft rule set (lane R, branch `goat2_os_side_effects`, 2026-12-07). Findings tables are filled in
by the audit; this file becomes the rule set of record when the lane lands.

## Why

On 2026-12-07 Windows Terminal windows popped on a Windows machine and a TCC prompt blocked a Mac after an update.
The owner asked for every rule of this kind to be checked at once. A prompt, window, sound or dialog that the person
did not cause right then is a bug: it interrupts work, it trains people to click "Allow" without reading, and on an
unattended machine (a lane Mac, a fleet node) it blocks work until someone walks over.

## The rule

GOAT (the app, the host, Pen, every helper and every child GOAT starts for its own bookkeeping) causes an OS-level
prompt, window, focus change, sound or system state change only as the direct result of something the person just did
in GOAT (a click, a typed command, a setting they turned on), or an agent tool call the person allowed (computer use,
browser, device). Background work (startup, polling, updates, sync, discovery, health checks) reads state with
non-prompting APIs and degrades quietly when access is missing; the UI then offers the action that asks.

Two lanes own two instances already: lane W (Windows console windows, `CREATE_NO_WINDOW` and spawn ratchets,
branch `goat2_win_no_window_pc1`) and lane M (macOS TCC identity across updates for host/helpers on external
volumes, branch `goat2_mac_tcc_external_volume`). This file lists them for completeness and links their work; it
does not duplicate it.

## Rules (draft)

| ID | Rule | Platforms |
|---|---|---|
| OS-TCC | No prompting TCC API (Screen Recording, Accessibility, Automation/AppleEvents, Input Monitoring, Microphone, Camera, Bluetooth, Photos, Contacts, Calendars, Speech) runs outside a person-initiated action; background code uses preflight-only reads (`CGPreflightScreenCaptureAccess`, `AXIsProcessTrusted`, `getMediaAccessStatus`, `AEDeterminePermissionToAutomateTarget(..., askUserIfNeeded=false)`). Identity across updates: lane M. | macOS |
| OS-FOLDERS | No background enumeration, watch or read of TCC-protected locations (`~/Desktop`, `~/Documents`, `~/Downloads`, iCloud Drive, removable and network volumes, other apps' containers) unless the person chose that path. | macOS |
| OS-LOCALNET | Multicast, broadcast or LAN-address traffic only after the person enabled a LAN feature (joining a mesh); the app bundle that is the responsible process carries `NSLocalNetworkUsageDescription` (and `NSBonjourServices` if Bonjour APIs are used). | macOS 15+ |
| OS-KEYCHAIN | No Keychain read of another app's item, and no `/usr/bin/security` call, outside a person-initiated action; GOAT's own items are read by the identity that wrote them. | macOS |
| OS-LISTEN | Listeners bind loopback by default. A non-loopback listen or UDP bind (firewall prompt on macOS app firewall and Windows Defender Firewall) needs a person-enabled feature and a stable code identity, and is documented. Bound-only guard sockets never `listen()`. | macOS, Windows |
| OS-FOCUS | Helpers never show a Dock or taskbar icon and never take focus: helper bundles are `LSUIElement` / accessory policy, Electron windows that open without a click use `showInactive`, no `app.focus({steal:true})`, no `activateIgnoringOtherApps` from background code. | all |
| OS-CONSOLE | No console window from a background spawn on Windows (`CREATE_NO_WINDOW`). Owned by lane W. | Windows |
| OS-LAUNCH | No browser, Finder/Explorer, file manager or other app is opened (`openExternal`, `open`, `xdg-open`, `explorer`, `ShellExecute`) without a person gesture or an allowed agent tool call; never `ShellExecute` a file whose type may have no handler ("How do you want to open this?"). | all |
| OS-ELEVATE | No UAC, `sudo`, `pkexec`, polkit or administrator-password prompt from GOAT; per-user installs; manifests `asInvoker`. | all |
| OS-QUARANTINE | Binaries GOAT downloads and runs (helpers, runtimes, browsers) never raise Gatekeeper or SmartScreen dialogs: signed, or quarantine handled at install, never launched through the shell's "open". | macOS, Windows |
| OS-DEVTOOLS | No call to a macOS developer-tool shim (`/usr/bin/git`, `python3`, `xcrun`, `clang`, `make`) from background code when the Command Line Tools are missing ("install developer tools" dialog). | macOS |
| OS-CREDS | Background git/ssh never pops a credential GUI (`GIT_TERMINAL_PROMPT=0`, `GCM_INTERACTIVE=never`, empty `GIT_ASKPASS`/`SSH_ASKPASS`, `SSH_ASKPASS_REQUIRE=never`, `BatchMode=yes`). | all |
| OS-NOTIFY | System notifications only for events the person subscribed to, coalesced, and never for the thread already in front of them. Linux: no `notify-send` from helpers. | all |
| OS-SOUND | Sounds only from a person's setting, from the UI process, never from helpers. | all |
| OS-SLEEP | Every sleep/display-sleep assertion has an owner, is released when its reason ends and on quit/crash; no `caffeinate` or assertion survives its work. | all |
| OS-BACKGROUND | Login items, LaunchAgents, scheduled tasks and systemd user units (macOS "Background Items Added" notification) are written only by an explicit install action; system units never. | all |
| OS-CLIPBOARD | No clipboard write without a person's action or an allowed agent tool call. | all |

## Plan

1. P (this file): rule list, sweep method, owners.
2. Audit: four parallel read-only terra audits on `origin/goat2`, one per family (macOS TCC/folders/Keychain/devtools;
   network listeners and Local Network across Rust, Go and Node; Windows/Linux elevation, launch, quarantine,
   credentials; focus, notifications, sounds, sleep, background items, clipboard). Each returns, per rule:
   violation sites (`path:line`), current state, existing enforcement, proposed enforcement and fix size.
3. Build: small, safe fixes with failing-first tests; source ratchets in `scripts/lib/ratchet-source.ts` for rules a
   pattern can hold (prompting TCC APIs, non-loopback binds, `focus({steal`, `activateIgnoringOtherApps`,
   `openExternal` outside the gesture path); larger items become `docs/backlog/` entries.
4. Check: ratchets, typecheck, the touched crates' tests; cheap checks on real machines (macOS here; Linux and
   Windows over SSH) where a rule can be observed.
5. Done: findings tables below, devlog entry, PR to `goat2`.

Research note: the owner asked for Aside research on how mature tools handle these prompts. On 2026-12-07 the Aside
account returned `402 Insufficient credits` for every session, so this rule set rests on GOAT's source and
platform documentation known to the lane; Aside research is NOT RUN.

## Findings

(filled by the audit)
