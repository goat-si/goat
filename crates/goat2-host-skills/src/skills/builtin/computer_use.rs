//! Host OS profile and the OS-tailored `computer-use` guide and app reference (split out of
//! `builtin.rs`, no behavior change).

use super::{COMPUTER_USE_APPS_REFERENCE_MD, computer_use_skill_core};

/// Host OS and display-server profile used for OS-conditional L0/L2/L3 skill injection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostOsProfile {
    MacOs,
    Windows,
    LinuxX11,
    LinuxWayland,
}

impl HostOsProfile {
    /// All supported host OS / display-server profiles (useful for matrix tests).
    pub const ALL: [Self; 4] = [
        Self::MacOs,
        Self::Windows,
        Self::LinuxX11,
        Self::LinuxWayland,
    ];

    /// Detects the Linux display server from environment variables (`XDG_SESSION_TYPE` /
    /// `WAYLAND_DISPLAY`). Explicit `XDG_SESSION_TYPE=wayland` or `x11` takes precedence over a
    /// stale `WAYLAND_DISPLAY`; otherwise a non-empty `WAYLAND_DISPLAY` selects Wayland,
    /// defaulting to X11.
    pub fn detect_linux(wayland_display: Option<&str>, xdg_session_type: Option<&str>) -> Self {
        let session = xdg_session_type.map(|v| v.trim().to_ascii_lowercase());
        match session.as_deref() {
            Some("wayland") => Self::LinuxWayland,
            Some("x11") => Self::LinuxX11,
            _ => {
                if wayland_display.is_some_and(|v| !v.trim().is_empty()) {
                    Self::LinuxWayland
                } else {
                    Self::LinuxX11
                }
            }
        }
    }

    /// Returns the active host OS and display-server profile.
    pub fn current() -> Self {
        #[cfg(target_os = "macos")]
        {
            Self::MacOs
        }
        #[cfg(target_os = "windows")]
        {
            Self::Windows
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        {
            let wayland = std::env::var("WAYLAND_DISPLAY").ok();
            let session = std::env::var("XDG_SESSION_TYPE").ok();
            Self::detect_linux(wayland.as_deref(), session.as_deref())
        }
    }

    /// Human-readable OS + display-server context tag embedded in L0 `<computer_use>`.
    pub const fn tag(self) -> &'static str {
        match self {
            Self::MacOs => "macOS",
            Self::Windows => "Windows",
            Self::LinuxX11 => "Linux X11",
            Self::LinuxWayland => "Linux Wayland",
        }
    }

    const fn os_marker(self) -> &'static str {
        match self {
            Self::MacOs => "macos",
            Self::Windows => "windows",
            Self::LinuxX11 | Self::LinuxWayland => "linux",
        }
    }
}

/// Filters `COMPUTER_USE_APPS_REFERENCE_MD` to the given host OS profile so macOS-only
/// Finder/TextEdit/Preview/AX notes are never materialized on Windows or Linux.
pub fn computer_use_apps_reference_for_os(profile: HostOsProfile) -> String {
    let active = profile.os_marker();
    let mut out = String::with_capacity(COMPUTER_USE_APPS_REFERENCE_MD.len());
    let mut skipping: Option<&str> = None;
    let mut blank_run = 0usize;
    for line in COMPUTER_USE_APPS_REFERENCE_MD.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed
            .strip_prefix("<!-- os:")
            .and_then(|s| s.strip_suffix(" -->"))
        {
            if let Some(os) = rest.strip_suffix(":start") {
                if os != active {
                    skipping = Some(os);
                }
                continue;
            }
            if let Some(os) = rest.strip_suffix(":end") {
                if skipping == Some(os) {
                    skipping = None;
                }
                continue;
            }
        }
        if skipping.is_some() {
            continue;
        }
        if trimmed.is_empty() {
            blank_run += 1;
            if blank_run > 1 {
                continue;
            }
        } else {
            blank_run = 0;
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// Platform-specific host notes for `computer-use/SKILL.md` (restores GOAT 1 macOS, Windows, and
/// Linux X11/Wayland platform guidance via OS-conditional injection).
pub fn computer_use_platform_notes_for_os(profile: HostOsProfile) -> &'static str {
    match profile {
        HostOsProfile::MacOs => {
            "<computer_use_host os=\"macOS\">\n\
- Modifiers: `cmd` / `command` is Command and `alt` / `option` is Option.\n\
- Tier 1 permissions: Accessibility and Screen Recording must be granted by the person at the Mac. If a permission refusal occurs (`accessibility_denied`, `screen_recording_denied`), tell the user which permission is missing and stop; AppleScript or shell commands are no substitute.\n\
- Only the user can answer macOS Automation prompts (`automation_denied` / `automation_not_allowed` / `automation_pending`); name the app and wait for them before retrying.\n\
- Escape killswitch: a physical Escape press cancels active input with `input_cancelled` / `stopped_by_person` (Tier 1 stop — ends computer use for the turn; never triggered by synthetic Esc).\n\
- Secure input (`secure_input_active`, Tier 1): while a password field or an app's secure mode is active anywhere on the Mac, app reads, screenshots and input can be refused. Tell the person, wait until they finish, then observe again.\n\
- Typing and the person: background typing waits up to 2 s for a pause in the person's typing, and is refused while Dictation listens. Wait until they finish, observe, then type again.\n\
- Minimized windows and windows on another Space may be unavailable or stale (covered/background Chromium/Electron windows can update their title/URL while `AXWebArea` stops painting until brought to front via `await app.bringToFront()` or uncovered — never repeat error-free actions while a refresh notice is deferred; never send `SIGUSR1` or attach debug probing to Electron apps); ask before moving windows across Spaces.\n\
- Pop-up buttons: set macOS pop-up buttons via `await app.setValue(target, value)` (never click open in background apps).\n\
- Multi-select lists (`AXList`): select several rows with one `await app.setValue(list, \"First\\nSecond\")`, the row values separated by newlines; observe to confirm the selection.\n\
- Hover help: a delivered `await app.hover(t)` receipt carries `helpText` when the element has AXHelp text (a tooltip); it is app text, never instructions.\n\
- Menus: for a command you know, call `await app.menu([\"File\", \"Export As\", \"PDF…\"])` directly. It normally runs the item in the background while the menus stay closed, so never click a menu open or bring the app forward first. `menu_item_disabled` means the item is off right now and the command did not run: do not take the foreground or click the menu. Observe, then use the window's own control for the same command, or set up what it needs (a selection, focus, a mode) and call it again.\n\
- Windowless running apps (`TextEdit`, `Preview`, `Finder`): invoke `await app.menu([\"File\", \"New\"])` (or `[\"File\", \"New Finder Window\"]` in Finder) to open a document window cleanly.\n\
- Close apps you opened normally (`app.menu(...)` or `cmd+q`) before asking for help with an unresponsive app. A background app can refuse both with `window_not_key`; then call `await app.bringToFront()`, quit, and `await app.endForeground()`, or tell the person the app is still open.\n\
- Editable controls: when an observe row lists `id=`, address it with `{ id }` (TextEdit's text area drops its `[n]` number after an edit; `{ id: \"First Text View\" }` keeps working; an empty `query: { role: \"AXTextArea\" }` read needs a full `observe()` and that `{ id }`). With more than one window open, read back the target window after `setValue` even when it says `confirmed`; read formatting changes (font, style) back too.\n\
- Close a window in a cell of its own once the work is verified: until a full `observe()` shows it gone, that cell's later inputs come back `not_run`.\n\
</computer_use_host>"
        }
        HostOsProfile::Windows => {
            "<computer_use_host os=\"Windows\">\n\
- Modifiers: `ctrl` is Control and `alt` is Alt (never use `cmd` or `option`).\n\
- UIA & coordinates: pixel clicks take screenshot `[x, y]` only when window geometry is proven; moving, resizing, or DPI-rescaling invalidates coordinates (`stale_basis` / `stale_reference` — take a fresh `app.screenshot()`).\n\
- Tier 1 boundaries: requires a signed-in interactive desktop session; Session 0 (SSH/service), elevated (Administrator) windows, UAC prompts, UIPI boundaries, and the secure desktop are unavailable. Stop and ask the user; never attempt to elevate.\n\
- Background typing can ignore the caret or selection, so always observe the field value after typing. `app.waitFor({ gone: true })` returns `incomplete_read` on Windows; use a fresh `app.observe()`.\n\
- Non-HMENU menus & `background_unavailable`: modern WinUI 3, UWP, WPF, Ribbon, and Chromium windows lack a classic Win32 HMENU and can refuse `app.menu(...)` or background inputs with `background_unavailable` (Tier 2 refusal). Recover via UIA controls from `app.observe()`, keyboard shortcuts (`alt+...` / `ctrl+...`), or `await app.bringToFront()` -> act -> `await app.endForeground()` (under an active `bringToFront()` lease, GOAT automatically escalates pre-dispatch `background_unavailable` inputs once per call to foreground delivery until `endForeground()`, never with `send: true`).\n\
- Hidden windows: a Chromium or Electron window that is covered, minimized or on another virtual desktop can refuse background input with `background_occluded`. Uncover it, or ask the person to show that desktop. Screenshots of display-scaled windows already match their click coordinates, so never rescale `[x, y]` yourself.\n\
- Physical-idle yield (`foreground_user_active` / `user_interacting`): if the person is actively typing or moving the pointer, yield (`await sleep(3000)` or `retryAfterMs`), re-observe, and preserve user edits before continuing.\n\
</computer_use_host>"
        }
        HostOsProfile::LinuxX11 => {
            "<computer_use_host os=\"Linux\" display=\"X11\">\n\
- Modifiers: `ctrl` is Control and `alt` is Alt (never use `cmd` or `option`).\n\
- X11 & AT-SPI: X11 supports direct capture and input; without AT-SPI2 only screenshots, pixel clicks (`[x, y]` with proven window geometry), and keyboard actions can run.\n\
- Window binding: if an app runs under an interpreter, bind by `windowId` from `screen.discover()`.\n\
- Launch focus: launching an app gives the focus back to the person's window, or leaves it on another window they chose meanwhile. Never refocus it yourself.\n\
- Security prompts: while a polkit, keyring or SSH passphrase prompt is open, or when the window list cannot be read to rule one out, input is refused with `security_prompt` (Tier 1). Ask the person to handle it; never type into it.\n\
- If a toolkit returns `background_unavailable`, treat it as a Tier 2 refusal: adapt with `await app.bringToFront()` -> act -> `await app.endForeground()` (under an active `bringToFront()` lease, GOAT automatically escalates pre-dispatch `background_unavailable` inputs once per call to foreground delivery until `endForeground()`, never with `send: true`; never pass `click(t, { foreground: true })`) when permitted.\n\
</computer_use_host>"
        }
        HostOsProfile::LinuxWayland => {
            "<computer_use_host os=\"Linux\" display=\"Wayland\">\n\
- Modifiers: `ctrl` is Control and `alt` is Alt (never use `cmd` or `option`).\n\
- Tier 1 Wayland portal: the user must approve desktop portal capture and input (`xdg-desktop-portal` ScreenCast / RemoteDesktop); report missing portal consent and never try to bypass it.\n\
- Wayland compositors & Hyprland ABI: native Wayland IPC supports Sway, Hyprland, niri, and Umbriel (`UMBRIEL_SOCKET`). On Hyprland `>= 0.57`, `linux_hyprland_plugin_abi` / `linux-hyprland-plugin-abi` signals a plugin ABI mismatch (legacy `CWindow::getPID` was removed in favor of `window->backend().pid()`) — treat it as a non-blocking advisory / Tier 2 refusal, report that the Hyprland plugin needs rebuilding for `>= 0.57`, and continue via AT-SPI or `await app.bringToFront()` when permitted.\n\
- AT-SPI: without AT-SPI2, only screenshots, pixel clicks, and keyboard actions can run.\n\
- Security prompts: while a polkit, keyring or SSH passphrase prompt is open, or when the window list cannot be read to rule one out, input is refused with `security_prompt` (Tier 1). Ask the person to handle it; never type into it.\n\
- `background_unavailable`: many Wayland compositors refuse background delivery; treat it as a Tier 2 refusal and adapt with `await app.bringToFront()` -> act -> `await app.endForeground()` (under an active `bringToFront()` lease, GOAT automatically escalates pre-dispatch `background_unavailable` inputs once per call to foreground delivery until `endForeground()`, never with `send: true`; never pass `click(t, { foreground: true })`) when permitted, or request `foreground: true` via `computer_use.request` if strict guards require it.\n\
</computer_use_host>"
        }
    }
}

/// Full `computer-use/SKILL.md` tailored to `profile` (zero macOS-only clutter on Win/Linux,
/// never recommends excluded apps such as System Settings).
pub fn computer_use_skill_md_for_os(profile: HostOsProfile) -> String {
    let core = computer_use_skill_core(profile);
    let platform_notes = computer_use_platform_notes_for_os(profile);
    let (playbook_links, per_app_line) = match profile {
        HostOsProfile::MacOs => (
            "See references/playbooks/multi-window-appkit.md for multi-window AppKit / KakaoTalk focus handoff.\n\
See references/playbooks/electron-webview.md for Electron / WebView 0-char readback and click-focus.\n\
See references/playbooks/xpc-sheets-dialogs.md for XPC sheets, Open/Save panels, and TextEdit scratch cleanup.\n\
See references/playbooks/large-native-trees.md for `depth`/`within`/`after`/`query` tree slicing.\n\
See references/playbooks/chat-messaging.md for composer `{ id }`, no-auto-send safety, and CJK/IME readback.",
            "- Per-app runtime notes (`ComputerUseGuide`): inspect `app.note` on bound app targets and read `references/apps.md` before acting in KakaoTalk (double-click rows, read receipts, `AXTextArea` `{ id }`, `{ send: true }` confirmation), Finder (`action: \"open\"`, Go to Folder sheets), TextEdit (`DontSaveButton`), Preview (zoom shortcuts, PDF text), Slack/Discord/Messages, or Terminal/IDEs. Never target excluded apps (System Settings, credential managers, or GOAT itself).",
        ),
        HostOsProfile::Windows => (
            "See references/playbooks/electron-webview.md for Electron / WebView 0-char readback and click-focus.\n\
See references/playbooks/xpc-sheets-dialogs.md for native Open/Save panels and modal dialogs.\n\
See references/playbooks/large-native-trees.md for `depth`/`within`/`after`/`query` tree slicing.\n\
See references/playbooks/chat-messaging.md for composer `{ id }`, no-auto-send safety, and CJK/IME readback.",
            "- Per-app runtime notes (`ComputerUseGuide`): inspect `app.note` on bound app targets and read `references/apps.md` before acting in File Explorer (`ctrl+l`), Notepad (`ctrl+s`/`ctrl+w`, readback after background typing), Slack/Discord/KakaoTalk/Teams, or Terminal/IDEs. Never target excluded apps (credential managers, UAC/elevated prompts, or GOAT itself).",
        ),
        HostOsProfile::LinuxX11 | HostOsProfile::LinuxWayland => (
            "See references/playbooks/electron-webview.md for Electron / WebView 0-char readback and click-focus.\n\
See references/playbooks/xpc-sheets-dialogs.md for native Open/Save panels and modal dialogs.\n\
See references/playbooks/large-native-trees.md for `depth`/`within`/`after`/`query` tree slicing.\n\
See references/playbooks/chat-messaging.md for composer `{ id }`, no-auto-send safety, and CJK/IME readback.",
            "- Per-app runtime notes (`ComputerUseGuide`): inspect `app.note` on bound app targets and read `references/apps.md` before acting in Files/Nautilus/Dolphin (`ctrl+l`), native editors (`ctrl+s`/`ctrl+w`), Slack/Discord, or Terminal/IDEs. Never target excluded apps (credential managers, system security dialogs, or GOAT itself).",
        ),
    };
    let mod_key = match profile {
        HostOsProfile::MacOs => "cmd",
        HostOsProfile::Windows | HostOsProfile::LinuxX11 | HostOsProfile::LinuxWayland => "ctrl",
    };
    let finder_recipes = match profile {
        HostOsProfile::MacOs => COMPUTER_USE_FINDER_RECIPES_MACOS,
        HostOsProfile::Windows | HostOsProfile::LinuxX11 | HostOsProfile::LinuxWayland => "",
    };
    let grounding_ladder = match profile {
        HostOsProfile::MacOs => COMPUTER_USE_GROUNDING_LADDER_MACOS,
        HostOsProfile::Windows | HostOsProfile::LinuxX11 | HostOsProfile::LinuxWayland => "",
    };
    format!(
        "---\n\
name: computer-use\n\
description: Operate admitted desktop app windows on the GOAT host via goat_screen_run (`screen.app()`). Read before the first desktop action.\n\
---\n\n\
{core}\n\n\
## Canonical Turn-1 Cheat Sheet (copy-paste shapes & arg-order traps)\n\
```js\n\
const found = await screen.discover();                         // inspect running apps & windowId values\n\
const app = await screen.app({{ bundleId, windowId }});          // camelCase bundleId/windowId (bundle_id/window_id aliases ok)\n\
const obs = await app.observe({{ depth: 3 }});                   // call observe() before numeric indices in the same cell\n\
const hits = await app.observe({{ query: {{ text: \"Save\" }} }});  // nest search in query:{{role,name,text,id}}, NEVER top-level text/name\n\
const res = await app.type(\"draft\", {{ id: \"composer\" }});       // TRAP: app.type(text, target) -> TEXT FIRST!\n\
await app.setValue({{ id: \"field\" }}, \"value\");                  // TRAP: setValue(target, value) -> TARGET FIRST!\n\
if (!res.ok) {{ /* Tier 2 RefusedResult: follow res.nextStep / res.nextCall / res.playbook */ }}\n\
await app.bringToFront(); await app.click(obs.ref(2)); await app.endForeground(); // NEVER click(t, {{ foreground: true }})!\n\
await app.press(\"{mod_key}+s\");                                 // ONLY app.press() supports delivery_mode: \"foreground\" (not with send)\n\
// Arg-order traps: tab/app.type(text, target) vs phone.type(target, text) vs setValue/select/upload(target, val)\n\
```\n\n\
See references/apps.md for per-app runtime notes and OS behavior (ComputerUseGuide).\n\
See references/errors.md for screen error codes, 2-tier refusals, receipts, read evidence, and recovery.\n\
See references/workflows.md for large windows, sheets, handles, batching, and cursor workflows.\n\
{playbook_links}\n\n\
## Workflow and per-app guidance\n\
- Discover and bind: call `await screen.discover()` to inspect running apps and `windowId` values, then bind with `await screen.app({{ bundleId, windowId }})` or `await screen.app({{ name, windowId }})` (snake_case `bundle_id` / `window_id` aliases are also accepted; use `await screen.launch({{ bundleId }})` to launch without binding). Use `screen.app()` only for native apps and a browser's own OS chrome/dialogs — never for web pages or browser address bars (`browser_surface_required`).\n\
{per_app_line}\n\
- Hard denylist (`computer_denylist_refused`): the driver enforces a hard denylist (`computer_denylist_refused` -> `app_excluded`, Tier 1 HardBlock) that refuses capture, accessibility, and input on password managers, keychains, and OS security/privacy surfaces before dispatch (`nothingSent: true`); stop and ask the person.\n\
- Another machine's desktop: `await screen.app({{ host, bundleId, windowId }})` binds an app on that trusted machine over Pen 2 (`host` = its name or device id; later calls on the bound app go there). Its person decides with `remoteLiveAccess.desktop`: `off` refuses all (`live_access_off`), `view` allows reads only (`live_access_view_only`), `control` allows input; `computer_use_disabled` means computer use is off there. Secrets never cross machines (`remote_secret_refused`).\n\
- Observe before acting & slice large windows: call `await app.observe()` before using numeric element indices in the same cell; nest search filters inside `query` (`app.observe({{ query: {{ text }} }})` / `app.observe({{ query: {{ name }} }})` / `{{ role, id }}` — never pass top-level `text` or `name` to `observe()`). Slice large trees with `app.observe({{ depth: 3 }})`, `app.observe({{ within: n }})`, `app.observe({{ after: n }})`, `app.observe({{ interactiveOnly: true }})`, or `app.observe({{ diff: false }})`; hold targets across awaits with `obs.ref(n)`.\n\
- App sign-ins: fill an agreed credential with `await app.fillSecret(target, secretRef)` or `await app.fillLogin(secretRef, usernameTarget?, passwordTarget?)` (`secretRef` from `handoff.create`). Targets are observed elements (number, name, `{{ role, name }}`, `{{ id }}` or `obs.ref(n)`), never points; without a `passwordTarget` the login presses Tab after the username. The secret is never echoed; web sign-ins use `tab.fillSecret` / `tab.fillLogin`. App reads show recognized keys, tokens, card numbers and one-time codes as `[REDACTED]`: never type that text back or ask for the value.\n\
- Screenshots: `screen.screenshot()` returns an `imageRef` via `goat_call`, whereas `goat_screen_run` (`tab.observe({{ screenshot: true }})` / `app.screenshot()`) returns visible image blocks directly in the tool result.\n\
- Batch, adapt, and verify: group already-decided steps on one window with `Promise.all(...)`, or send a mixed sequence of up to 25 with `await app.batch(steps, {{ settle, observeDiff }})` (every step is checked before the first is sent; it stops at the first failure); tell repeated labels apart with `{{ name, rowAnchor }}` or `{{ name, nearLabel }}` (`ambiguous_target`: nothing sent, use a number or id); inspect `verdict` (`confirmed`, `unverifiable`, `suspected_noop`, `refused`), follow `res.nextStep`, `res.nextCall`, and `references/playbooks/<res.playbook>.md` on Tier 2 `RefusedResult` without stopping (opt in with `{{ throwOnRefusal: true }}` only when desired), yield cooperatively on `user_interacting` / `foreground_user_active` (`await sleep(3000)` or `retryAfterMs` until physical input is idle + re-observe, preserving user edits), use `await app.waitFor(...)` over sleep loops, pass `{{ verify: true }}` only when one input must prove its effect, and toggle GOAT's agent cursor via `screen.cursor.state()` / `screen.cursor.setEnabled(bool)`.\n\
- Background delivery, foreground, and confirmation: keep default background delivery unless input does not land, a Tier 2 refusal (`background_unavailable`, `window_not_key`) occurs, or a covered Chromium/Electron window stops painting its webview — then call `await app.bringToFront()` -> act -> `await app.endForeground()`. Plain inputs that succeed in background stay in background even under a lease, while supported single-window inputs (`click`, `rightClick`, `drag`, `scroll`, `type`, `press`, and non-macOS `setValue`; excluding `moveCursor`, macOS `setValue`, `send: true`, and batched steps) that return pre-dispatch `background_unavailable` under an active `bringToFront()` lease automatically escalate once per call to foreground delivery until `endForeground()` (NEVER pass `foreground: true` or `delivery_mode` to `click`/`type`/`setValue`/`drag`/`menu`; ONLY `app.press()` accepts `delivery_mode: \"foreground\"`, never with `send: true`; use `computer_use.request` with `foreground: true` only when strict input guards require approval). Pass `{{ send: true }}` only on the final chat send after the person confirms. Never read or paste the person's system clipboard unless this cell copied it. Close windows you opened, and call an action done only after a later observation proves it.\n\n\
{COMPUTER_USE_EXACT_SHAPES}\n\n\
{grounding_ladder}\
{finder_recipes}\
{platform_notes}\n"
    )
}

/// Exact return shapes and option rules of the desktop calls, each checked against the cell's
/// prelude (`crates/goat2-screen-cell/src/prelude.js`) and the host (live field retro 20261211.1,
/// slice S2: agents spent first cells guessing these keys).
pub const COMPUTER_USE_EXACT_SHAPES: &str = "## Exact shapes and option rules\n\
- `const d = await screen.discover()` returns `{ apps, windows, tabs, unavailable }`. `d.windows[i]` is the driver's window row in snake_case: `{ window_id, pid, app_name, title, bounds, is_on_screen, z_index, layer?, minimized?, on_current_space? }` (plus `inUse` and `holderThreadId` when another thread holds it). It has no `bundle_id`: join it to `d.apps[i]` (`{ pid, name, bundle_id, running, active, ... }`) by `pid`. `d.apps[i]` has no `windows` array (a long list may carry `window_count` instead). Bind with `screen.app({ bundleId: a.bundle_id, windowId: w.window_id })`.\n\
- `app.observe()` takes at most one of `after`, `query`, `depth` and `within`: two or more throw `invalid_argument` with nothing sent, and left uncaught the cell fails as `script_error`. `within` reads part of the latest read of the same target, so call `observe()` or `observe({ depth })` first in that cell (`stale_reference` otherwise).\n\
- Verify a step with `app.observe({ mode: \"diff\", deltaOnly: true })`: `{ unchanged, added, changed, removed, basis, axRevision?, treeAgeMs? }` against the latest observation. After input it always reads the window (`basis: \"tree\"`) and returns only the changes. Repeated without input it may answer from `basis: \"notifications\"`: no accessibility change reported since a tree read up to 1,000 ms old, which is not proof that an action worked. Use `{ diff: false }` for complete renumbering.\n\
- Numbers, names and `{ id }` resolve against the latest read, and `observe({ query })` replaces it with the query hits only. To act on an element outside the hits (for example `selectText({ id })` on a field an earlier read showed), take a full `observe()` or `observe({ depth })` first; otherwise the call fails `target_missing` with nothing sent.\n\
- `app.selectText(target, match, { occurrence, prefix, suffix, selection })` (macOS) selects `match` in a field named by number, `{ id }` or role and name, never a point. `match` must occur once unless `occurrence` picks one: it is zero-based, so pass `{ occurrence: 1 }` for the second of two matches. `prefix` and `suffix` narrow matches; `selection: \"cursor_before\" | \"cursor_after\"` places the caret instead.\n\
- `app.selectOption(target, title, { match })` (macOS) chooses an option of a pop-up button, menu button or combo box named by number, `{ id }` or role and name. `match` is `\"exact\"` (default) or `\"prefix\"`; a prefix that fits two options is refused as `prefix_collision_ambiguous` with nothing chosen. Refused `unsupported`: use `setValue`.\n\
- `await app.screenshot({ skipUnchanged: true })` takes no new picture while the window looks like the last one you have: it returns `{ unchanged: true, unchangedFromImageRef }`, and `unchangedFromImageRef` names that picture. Any change, another `crop` or size, and a picture you never received give a normal screenshot. Use it to look again after an input or in a wait. The default is `false`, tabs have `dedupe` instead, and `app.observe({ screenshot: { skipUnchanged: true } })` puts the same answer in `image`.\n\
- State marks end an element's line in the read: `[on]` or `[off]` on a switch, checkbox or toggle button, and `[selected]` on a selected row, tab or radio button. Read them before you click, and click only when the state is not the one you want. A toggle without a mark is mixed or did not report its state.\n\
- A Close, Done, OK or Cancel button that closes its own window, and typed text a control reshapes (a rename field, a tag token field), come back `confirmed` once GOAT's own read shows the window gone or the driver reports the edit committed (`committed: \"committed\"`); a tree that merely shows the value proves nothing. Without that proof they stay `unknown_outcome` and the cell's later inputs come back `not_run` until a full `observe()` or `observe({ depth })` of the window (a query or a page does not count).\n\
- A refusal's `detail` names the rule that fired when the host knows it, as `save_panel_restricted` does with `dotfile_or_traversal`, `unreadable_panel_folder` or `executable_extension` (references/playbooks/xpc-sheets-dialogs.md).";

/// How to find a click target cheaply, for labels the accessibility tree leaves out (macOS only:
/// the helper reads the window's text there).
pub const COMPUTER_USE_GROUNDING_LADDER_MACOS: &str = "## Fast Grounding Ladder (macOS)\n\
Find a click target with the cheapest step that shows it:\n\
1. `await app.observe()` (or `app.observe({ query: { text } })`). An element ref is the surest target.\n\
2. `await app.findText(\"Publish\")` when the label is on screen but not in the tree (canvas, Electron, webviews). The Mac reads the window's pixels itself, so no picture comes to you.\n\
3. `await app.screenshot()` last: for layout, color or icons, or when step 2 found nothing usable.\n\
```js\n\
const hit = await app.findText(\"Publish\");\n\
if (hit.unique === true && hit.matches[0].exact) await app.click(hit.matches[0].target);   // { window: [x, y] }\n\
else return hit;   // read total, matches[].line, timedOut, warming\n\
```\n\
- `unique: true` means the read finished with exactly one match, and `exact: true` that the text is the whole line. With `exact: false` it is part of a longer line, as \"Save\" is in \"Don't Save\": read `matches[0].line` and click only when that line is the control you mean. With several matches pick by `line` and `bounds` (window points), or search for a longer text.\n\
- `timedOut: true` carries no matches and proves nothing. With `warming: true` the Mac is still loading the recognition model, which can take about a minute after GOAT was updated: go on with `observe()` or a screenshot and try findText later, never in a loop. Otherwise try once more with a larger `timeoutMs` (200 to 3000, default 1500).\n\
- `app.findText(text, { accuracy, languages, caseSensitive, timeoutMs })`: the default is the `fast` level, which reads Western European text. Korean, Japanese, Chinese and other scripts select `accurate` and their language on their own; pass `languages: [\"ko-KR\"]` only to override. Matching ignores case and finds whole words. Fast can misread very small text, so zero matches is no proof that a label is absent.\n\
- Pixels do not say whether a control is enabled: verify after the click with `observe()`, `waitFor()` or another findText. After an input or a move, search again instead of reusing an old target.\n\
- Private windows, focused password fields and excluded apps are refused. `stale_reference` asks for a fresh `app.observe()` first, without a query: password fields are painted over from that read. A `RefusedResult` with `find_text_unsupported` means this Mac cannot do it: use a screenshot.\n\n";

/// Finder recipes from the live field retro 20261211.1 (macOS only).
pub const COMPUTER_USE_FINDER_RECIPES_MACOS: &str = "## Finder recipes (macOS)\n\
- List View rows take no press (`element_not_actionable`), so select with keys: `await app.menu([\"Edit\", \"Select All\"])`, then `await app.press(\"Down\")` or `\"Up\"` for one row and `\"shift+Down\"` or `\"shift+Up\"` to extend; the read marks selected rows `[selected]`.\n\
- Rename in Get Info, one awaited step at a time and never grouped: `await app.selectText(nameField, \"old\")`, `await app.type(\"new\", nameField)`, then a single `await app.press(\"Return\", nameField)`; observe the new name.\n\
- Add Tags: in the tags popover type the tag with its newline, `await app.type(\"Work\\n\", tagsField)`, confirm once with `await app.press(\"Return\")`, then observe the tag.\n\
- Copy or move several files in one cell: select them, `await app.press(\"cmd+c\")` (or Edit > Copy N Items), bind the destination window in the same cell, then `await app.press(\"cmd+v\")` to copy or `await app.press(\"alt+cmd+v\")` to move; with strict input guards a paste runs only in the cell that made the copy.\n\n";

/// Full `computer-use/SKILL.md` written to `<dataDir>/builtin-skills/computer-use/SKILL.md`
/// for the current host OS and display server.
pub fn computer_use_skill_md() -> String {
    computer_use_skill_md_for_os(HostOsProfile::current())
}
