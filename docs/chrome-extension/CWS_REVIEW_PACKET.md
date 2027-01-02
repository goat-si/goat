# GOAT Browser Bridge — Chrome Web Store Review Packet

This document provides the complete submission, permission justification, privacy disclosure, asset inventory, demo screencast script, and reproducible verification instructions for the **GOAT Browser Bridge** Manifest V3 extension (`apps/chrome-extension/`).

---

## 1. Single Purpose Statement

> **Single Purpose:** Connects the user's locally installed GOAT desktop or CLI assistant to explicitly selected browser tabs under visible human control, enabling observation and automation without broad site permissions. The connection is local unless the user turns on remote use in GOAT.

Every manifest permission, background service worker module, popup control, and options toggle exists strictly to deliver this bridge.

---

## 2. Permission Justifications

### 2.1 Required Permissions (6 total)

| Permission | Justification & Minimization Controls |
|---|---|
| **`debugger`** | Required to dispatch trusted pointer/keyboard input (`Input.*`), read the semantic accessibility tree (`Accessibility.getFullAXTree`), run page-isolated observation scripts without altering page CSP (`Page.createIsolatedWorld` with `grantUniversalAccess: false`), and apply fail-closed redaction before screenshots. MV3 does not allow `debugger` as an optional permission. Attachment is strictly minimized: **lazy attach** only when a command targets a tab, **30 s idle auto-detach**, **immediate detach at agent turn end**, **zero attachment during `list_tabs`**, and **permanent human yield** when the user clicks Cancel on Chrome's yellow debugger infobar (`canceled_by_user` never auto-reattaches). |
| **`nativeMessaging`** | Required to communicate exclusively with the user's locally installed `goat2-host` binary via the OS-registered native messaging host manifest (`com.goat.browser_bridge`). The OS manifest pins the exact fixed Chrome extension ID in `allowed_origins`. Every connection runs a 4-step mutual HMAC-SHA256 handshake over OS-hardened local IPC (user-only UDS `0600` / Windows user-SID Named Pipe). Zero telemetry endpoints exist. No remote server is contacted unless the user turned on remote use (section 3). A user can instead pair over the loopback WebSocket described in section 3, which needs no additional manifest permission. |
| **`tabs`** | Required to enumerate non-incognito, non-restricted tabs (`list_tabs`), open agent-owned tabs (`open_tab`), close only agent-owned tabs (`close_tab`), and enforce fail-closed URL/origin validation (`stale_tab_mention`, restricted scheme, and blocked-host checks) prior to attaching. |
| **`tabGroups`** | Required to place agent-opened tabs inside a clearly labeled `"GOAT"` tab group so the user can visually distinguish assistant tabs from personal tabs. Claimed user tabs remain in place and are never moved into the agent group. Agent tabs are ungrouped before removal so Saved Tab Groups leave zero orphan chips; dragging a tab out of `"GOAT"` immediately yields control to the user. |
| **`storage`** | Required to persist a non-PII random per-profile `instanceId`, user-editable `profileLabel`, mutual HMAC pairing key and, once the user enters a pairing code, this profile's own WebSocket key and the public key of the paired GOAT (with remote use on, also its Pen node id, key and relay addresses) in `chrome.storage.local` (the profile's key stays when the pairing is removed), plus ephemeral non-secret tab/group/pause tracking across MV3 service worker restarts in `chrome.storage.session`. |
| **`alarms`** | Required to maintain a lightweight 0.5-minute watchdog alarm that recovers the local connection to GOAT after service worker suspension and defers extension update reloads until zero tabs are attached. |

### 2.2 Optional Permissions (2 total, off by default)

| Optional Permission | Justification & Minimization Controls |
|---|---|
| **`downloads`** | Off by default; requested only when the user enables download isolation in the Options page. When enabled, a `chrome.downloads.onDeterminingFilename` listener is armed **only** during bounded active download windows (default 30 s, max 60 s) and unregistered when idle and on startup. It isolates agent-triggered downloads into `goat-downloads/<session>/` and cancels executable extensions (`.exe`, `.msi`, `.dmg`, `.pkg`, `.app`, `.sh`, `.bat`, `.cmd`, `.ps1`, `.vbs`, `.scr`, `.jar`, `.apk`). |
| **`notifications`** | Off by default; requested only when the user enables desktop notifications in the Options page to surface local alerts when a potentially dangerous executable download is blocked. |

### 2.3 Hard Security & Policy Boundaries

- **Zero `<all_urls>` / Zero `host_permissions` / Zero `optional_host_permissions`**: No blanket host access is declared.
- **Zero `content_scripts` / Zero `externally_connectable` / Zero `web_accessible_resources`**: No scripts are injected into web pages on page load, and web pages cannot message the extension.
- **Zero remote code & zero dynamic evaluation**: Strictly enforced Content Security Policy (`script-src 'self'; object-src 'self'`). The static bundle gate (`pnpm --filter @goat2/chrome-extension lint:bundle`) fails the build if `eval(`, `new Function`, inline `<script>` blocks, remote `https://` script tags, `.map`, `.svg`, or `store-assets` appear anywhere in `dist/`.
- **Incognito permanently disallowed**: `"incognito": "not_allowed"` in `manifest.json`, reinforced by fail-closed checks in `urlGuard.ts`.
- **Restricted browser surfaces blocked**: `chrome://`, `chrome-extension://`, `devtools://`, Chrome Web Store (`chromewebstore.google.com`, `chrome.google.com/webstore`), Edge Add-ons, `file://` (unless explicitly opted in via Chrome's extension toggle), cloud metadata IPs (`169.254.169.254`, link-local IPv6 `fe80::/10`), and user-configured `blocked_browser_hosts` are rejected before attachment or navigation.

---

## 3. Privacy & Data Handling Disclosure

- **Data flow:** All tab metadata, DOM/accessibility observations, and screenshots travel by default over local OS stdio/IPC between Chrome and the user's locally running `goat2-host`. Alternatively, after the user types a one-time pairing code shown by GOAT, the same messages travel over one end-to-end encrypted WebSocket to `ws://127.0.0.1` (loopback, fixed port 17831), where only the paired `goat2-host` can read them. This is off until the user pairs. If the user also turns on remote use in GOAT, a separate switch that is off by default, and GOAT does not prove itself on the computer within 1.5 seconds, or nothing answers there, the extension connects to the relay servers GOAT named (`wss://`). It stops once GOAT tells it that remote use was turned off or this browser was removed. A browser that was not connected at that moment is refused by the user's Pen node and keeps trying through the relays. If remote use was turned off, that lasts until its next local connection to GOAT. If the browser was removed, it lasts until the user removes the pairing in the extension or pairs again. A relay forwards messages that are encrypted end to end between this browser and the user's own GOAT, and cannot read them. It does see the browser's IP address, the headers every browser WebSocket sends (with the extension's origin), the id of the user's Pen node, and the time and size of messages. The extension opens no other outbound HTTP or WebSocket connection, and no analytics or telemetry connection.
- **Zero PII & zero Google account collection:** The extension does not read Chrome identity APIs, does not collect Google account emails or user profiles, and uses only an opaque random 128-bit `instanceId` and user-editable display label (default `"Profile <6-hex>"`).
- **Sensitive field redaction & blind fill:** Password inputs and payment fields are masked before observation/screenshot capture, and secret injection runs in an isolated world without echoing plaintext back into extension logs or snapshots.
- **Data retention:** No browsing history or page contents are persisted by the extension. Ephemeral session tracking in `chrome.storage.session` is cleared automatically when the browser session closes.
- **CWS Privacy Practices certification:**
  - Collects user data: **to be decided before submission.** Processing happens in the browser and in the user's own GOAT, and without remote use nothing leaves the computer. With remote use on, relays carry end-to-end encrypted data that they cannot read, which the store may still count as transmitting.
  - Sells or transfers user data to third parties: **No**.
  - Uses data for advertising, creditworthiness, or lending: **No**.

---

## 4. Unlisted Pre-Review Submission Workflow & Checklist

Before promoting to public listing, submit an **Unlisted** build to validate CWS review expectations and lock the published Extension ID:

1. **Build & verify deterministic archive**
   ```bash
   pnpm --filter @goat2/chrome-extension typecheck
   pnpm --filter @goat2/chrome-extension test
   pnpm --filter @goat2/chrome-extension package:cws
   ```
   Confirm two consecutive `package:cws` runs output the identical SHA-256 digest and archive size `< 5 MiB`.
2. **Run real Chromium `--load-extension` E2E gate**
   ```bash
   pnpm --filter @goat2/chrome-extension test:e2e
   ```
   Confirm every E2E suite passes.
3. **Upload archive & listing assets in Chrome Web Store Developer Dashboard**
   - Package: `apps/chrome-extension/dist-cws/goat-browser-bridge.zip`
   - Visibility: **Unlisted** (for pre-review and initial Native Messaging ID pinning)
   - Store icon: `apps/chrome-extension/icons/icon-128.png`
   - Small promo tile: `apps/chrome-extension/store-assets/cws-promo-small-440x280.png`
   - Marquee promo tile: `apps/chrome-extension/store-assets/cws-promo-marquee-1400x560.png`
4. **Complete CWS Permission & Privacy forms**
   - Paste Single Purpose statement (§1) and per-permission justifications (§2).
   - Attach the 60-second demo screencast (§6) and reference this review packet and local stub reproduction (§7).
5. **Pin published Extension ID**
   - The store assigned `fodmohimalfkpfejpkcfcjmibgjncleo` ([listing](https://chromewebstore.google.com/detail/goat-browser-bridge/fodmohimalfkpfejpkcfcjmibgjncleo)). `PUBLISHED_EXTENSION_ID` in `crates/goat2-host-screen/src/chrome_bridge/installer.rs` is the only place that holds it: every bridge install allows it, and Settings links to its page. `GOAT2_CHROME_EXTENSION_ID` replaces it for a development build, which then has no store link.
   - The store refuses a version it already has. Raise `version` in `apps/chrome-extension/manifest.json` and `package.json` before each upload.
6. **Promote to Public** after unlisted review approval and live-host smoke verification.

---

## 5. Store & Icon Assets Inventory

> **Packaging rule:** Only the four raster bundle icons (`icons/icon-{16,32,48,128}.png`) are copied into `dist/icons/` and packaged inside `dist-cws/goat-browser-bridge.zip`. All `.svg` vector masters and everything under `apps/chrome-extension/store-assets/` are **strictly excluded** from `dist/` and the CWS ZIP (enforced by `scripts/lint-bundle.mjs` and `scripts/package-cws.mjs`).

### Bundle Icons (`apps/chrome-extension/icons/`)

| File | Dimensions | Packaged in ZIP? | Usage |
|---|---|---|---|
| `apps/chrome-extension/icons/icon-16.png` | `16x16` PNG | **Yes** (`icons/icon-16.png`) | Favicon / toolbar small size (`manifest.icons` & `action.default_icon`) |
| `apps/chrome-extension/icons/icon-32.png` | `32x32` PNG | **Yes** (`icons/icon-32.png`) | HiDPI toolbar icon (`manifest.icons` & `action.default_icon`) |
| `apps/chrome-extension/icons/icon-48.png` | `48x48` PNG | **Yes** (`icons/icon-48.png`) | Extensions management page (`manifest.icons` & `action.default_icon`) |
| `apps/chrome-extension/icons/icon-128.png` | `128x128` PNG | **Yes** (`icons/icon-128.png`) | CWS listing icon & install dialog (`manifest.icons` & `action.default_icon`) |
| `apps/chrome-extension/icons/icon.svg` | Vector master | **No** (source only) | Canonical square icon vector source |
| `apps/chrome-extension/icons/icon-toolbar.svg` | Vector master | **No** (source only) | Toolbar badge variant vector source |

### Chrome Web Store Promo Assets (`apps/chrome-extension/store-assets/`)

| File | Dimensions | Packaged in ZIP? | Usage |
|---|---|---|---|
| `apps/chrome-extension/store-assets/cws-promo-small-440x280.png` | `440x280` PNG | **No** (CWS Dashboard upload only) | CWS Small Promo Tile |
| `apps/chrome-extension/store-assets/cws-promo-small-440x280.svg` | Vector master | **No** (source only) | Source vector for Small Promo Tile |
| `apps/chrome-extension/store-assets/cws-promo-marquee-1400x560.png` | `1400x560` PNG | **No** (CWS Dashboard upload only) | CWS Marquee Promo Tile |
| `apps/chrome-extension/store-assets/cws-promo-marquee-1400x560.svg` | Vector master | **No** (source only) | Source vector for Marquee Promo Tile |

---

## 6. 60-Second Demo Screencast Script

Record at `1280x720` or `1440x900` (30 fps) with the extension toolbar popup and Chrome tab strip clearly visible:

- **0:00–0:10 — Install & Native Connection:** Open `chrome://extensions`, show **GOAT Browser Bridge** installed with its 6 declared permissions and `Allow in Incognito` disabled. Click the toolbar icon to display the status popup (`Connected` / `ON` badge, browser name, no controlled tabs, profile label at the bottom).
- **0:10–0:22 — Explicit Tab Open / Claim:** Trigger a local GOAT command to open a sample loopback page (appears inside the blue `"GOAT"` tab group) and show `list_tabs` returning metadata without attaching the debugger. Explicitly claim a user tab in place (remains outside the `"GOAT"` group).
- **0:22–0:35 — Visible Control & Yellow Debugger Infobar:** Issue an observation + click action. Show Chrome's native yellow `"GOAT Browser Bridge started debugging this browser"` infobar and the subtle in-page Shadow DOM control pill (`GOAT is controlling this tab` + `Take over` button).
- **0:35–0:48 — Immediate Human Yield:** Click **Cancel** on Chrome's yellow debugger infobar (or click **Take over** on the control pill). Show the debugger detaching immediately, the popup badge switching to `||` (`User in control`), and a follow-up assistant mutation being rejected fail-closed (`user_in_control`) with zero auto-reattach.
- **0:48–0:60 — Hand Back & Automatic Turn-End Detach:** Click **Hand back** in the popup, demonstrate `mustLookAgain` requiring a fresh observation before mutating, run one final read, end the turn, and show `chrome.debugger` detaching automatically and closing the agent tab with zero orphan tab groups.

---

## 7. Reproducible Local Stub Host Instructions for Reviewers

Reviewers can exercise the full extension end-to-end without installing any external service or cloud account by running the bundled local loopback stub host and Chromium E2E harness:

### Automated End-to-End Verification (All Suites)

```bash
# 1. Build the exact CWS bundle and verify static manifest/CSP/asset rules
pnpm --filter @goat2/chrome-extension build
pnpm --filter @goat2/chrome-extension lint:bundle

# 2. Run the automated real-Chromium --load-extension=dist verification
#    (Needs a Rust toolchain. Builds the bridge driver example, spawns an isolated
#     scratch Chromium profile, registers a temporary
#     NativeMessagingHosts/com.goat.browser_bridge.json pointing to that driver,
#     serves loopback fixtures on 127.0.0.1, and cleans up.)
pnpm --filter @goat2/chrome-extension test:e2e
```

To point the harness at a specific Chromium / Chrome for Testing binary:

```bash
GOAT2_CHROME_BIN="/path/to/Chromium" pnpm --filter @goat2/chrome-extension test:e2e
```

### Manual Interactive Inspection with Local Stub Host

1. Build `apps/chrome-extension/dist/` (`pnpm --filter @goat2/chrome-extension build`).
2. Load `apps/chrome-extension/dist/` as an unpacked extension in Chromium / Chrome for Testing (`chrome://extensions` -> **Developer mode** -> **Load unpacked**), and note the 32-character Extension ID.
3. Create a temporary Native Messaging host manifest in your test profile's `NativeMessagingHosts/com.goat.browser_bridge.json` pointing `"path"` to a script that runs `target/debug/examples/chrome_bridge_driver --chrome-native-host --data-dir <DIR> "$@"`, and `"allowed_origins": ["chrome-extension://<EXTENSION_ID>/"]`. Build it with `cargo build --locked -p goat2-host-screen --example chrome_bridge_driver`, and keep `target/debug/examples/chrome_bridge_driver <DIR>` running as the host.
4. Reload the extension in `chrome://extensions` and open the toolbar popup to inspect live mutual HMAC-SHA256 connection status, active tab controls (`Take over` / `Hand back` for one tab, `Pause GOAT` / `Resume GOAT` for the whole browser). Options holds the profile label, the optional permission toggles, `Detach all tabs` and the diagnostics.
