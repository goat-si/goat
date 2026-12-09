# Track 6A-2: blocked browser hosts and agent browser access, end to end

Date: 2026-12-09. Lane: goat2_track-6a2-browser-egress-settings. Base: origin/goat2 96ca4710a1.

## Audit (before build)

- enableAgentBrowserAccess: Rust HostSettings, update_settings, CLI, settings MCP (person-only), the runtime tab gate
  (crates/goat2-host-screen/src/screen/browser_policy.rs) and the mobile switch were wired by Part 6A-4. Missing: the Web
  Settings switch, and nothing stopped an agent tab that was already open when the switch went off.
- blockedBrowserHosts: the v1 TS contract, SETTINGS_ACCESS person-only and the mobile editor existed. Missing: the Rust
  HostSettings field, any enforcement in the Electron egress guard (apps/desktop/src/preview/automation/egressGuard.ts) or
  the browser-helper (apps/browser-helper/src/egressPolicy.ts), and the Web editor. session.ts advertised capability
  blockedBrowserHosts: false.
- GOAT 1 semantics (packages/shared/src/preview.ts isBlockedBrowserUrl on dev): a listed host blocks itself and every
  subdomain; IP literals match exactly; ports are ignored. GOAT 1 also closes tabs on a blocked host
  (apps/server/src/preview/blockedTabFence.ts).

## A-Gate (xai/grok-4.7 xhigh): FAIL on the first plan, redesigned

The first plan stamped the list only on the next tab frame. The A-Gate found two P0s and two P1s: open pages never saw a
change, the dispatcher's own refusal kept the frame from being written, older backends kept live tabs, a bad stored list
was trimmed, an unreadable settings file meant allow-all, and access off did not stop open tabs. All were fixed by the
design below.

## What changed

- **Contract** (crates/goat2-contracts): HostSettings.blocked_browser_hosts (strict decode: an entry that does not
  normalize, or more than 256, makes the file unreadable, never trimmed), update_settings.blockedBrowserHosts (whole-list
  replace, refused when invalid), the shared normalize/match in blocked_browser_hosts.rs, ScreenBrowserPolicy
  {generation, agentAccess, blockedBrowserHosts}, a required browserPolicy on HostFrame::ScreenTabRequest, the new live
  frame HostFrame::ScreenBrowserPolicy, and refusals blocked_host / blocked_hosts_unsupported.
- **Unreadable settings fail closed** (crates/goat2-host-kit/src/settings.rs): while settings.json cannot be read (or
  was written by a newer GOAT), agent browser access is off.
- **Host** (crates/goat2-host-screen): FallbackTabPort::install_browser_policy builds one live policy over the settings
  watch for the tab gate and both browsers. Every change gets the next generation and is applied at once: pushed to a
  desktop that listed "blocked_browser_hosts" (also on attach) and to the helper with set_policy. An incapable desktop gets
  Close for every agent tab it has shown and no other request while the policy is restrictive; an incapable helper (or
  one that does not confirm set_policy) is retired. Every request frame carries the policy. The tab dispatcher refuses
  blocked_host (nothing sent) for open/navigate/select/fetch URLs, credential origins and any call on a tab last seen on
  a blocked host (Close stays allowed).
- **Desktop** (apps/desktop): browserPolicy.ts holds the installed policy (strict parse, generation floor reset per
  attach); checkAgentEgressUrl consults it first, which covers will-navigate, will-redirect, the session webRequest
  dispatcher (main frame, subframes, XHR/fetch, WebSocket, redirects), popup opens and checkAgentUrlSync. The relay
  refuses a request without a valid policy (params_not_allowed, installed policy kept), applies screen_browser_policy at
  once and closes the agent tabs it no longer allows (relayBrowserPolicy.ts).
- **Browser-helper** (apps/browser-helper): browserPolicy.ts; isAllowedEgressHost and the SOCKS5 resolver (before DNS)
  consult it, so navigation, subrequests, route interception and every proxied connection follow it; tab_request
  requires browserPolicy; set_policy installs it and closes disallowed tabs (TabManager.closeTabsWhere); initialize lists
  "blocked_browser_hosts".
- **Surfaces**: host-ports settings (CLI and settings MCP) know blockedBrowserHosts as a person-only array key; Web
  Settings > Computer use > Agent browser card (switch + blocked hosts editor, read only with all environments
  selected, nine locales); session.ts drops blockedBrowserHosts: false and projects the host list for mobile (the
  existing mobile editor now shows it; phones cannot write host settings on GOAT 2).
- Ratchets: host-core production lines net 0 (+7/-7); no TS file over 1000 lines (tabManager.ts 999).

## Deferred (fix forward, recorded)

- WebRTC in Electron agent tabs is not covered by webRequest (A-Gate P2); the helper already disables non-proxied UDP.
- The Electron session dispatcher still lets a request without a webContentsId through (A-Gate P2, pre-existing).
- The helper's loopback bypass (<-loopback>) skips the SOCKS check; route interception still applies the list.
- Agent tabs a desktop opened under an earlier relay connection are not enumerated for closing after a reconnect; the
  egress guard still refuses every request they make under the installed policy.
- GOAT 1 per-project browser overrides (projectAgentBrowserAccessOverrides) stay host-wide only.
