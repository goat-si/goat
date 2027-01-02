# 2027-01-02: 3-Layer Self-Origin Protection & User-Reachable Local/VPN Sites

## Scope & Classification
- **Specs**: `L2-P1-03 + L1-P0-09`
- **Work class**: `C4` (security boundary across Chrome extension + host Chrome bridge + headless DirectCDP egress; UI: No)
- **Baseline commit**: `926123a41d`
- **Owned production files**:
  - `apps/chrome-extension/src/ipHostPolicy.ts`
  - `apps/chrome-extension/src/urlGuard.ts`
  - `apps/chrome-extension/src/debuggerCommandExec.ts`
  - `crates/goat2-host-screen/src/chrome_bridge/broker_allowlist.rs`
  - `crates/goat2-host-screen/src/direct_cdp/egress.rs`
- **Disjointness**: Zero edits to `apps/chrome-extension/src/{background.ts,auth.ts,popup/popup.ts}`, `crates/goat2-host-screen/src/screen/engines/chrome*`, or `crates/goat2-host-core/src/**`.

## Research Gate (`RESEARCH-GATE-01`)
- **Lane 1 (`3e8ff65f-863d-49c6-a8ed-9eb8c928662c`, Architecture Researcher)**:
  - Verified authoritative GOAT control UI origins (`app.trygoat.ai`, `nightly.app.trygoat.ai`, `auth.trygoat.ai`, `relay.trygoat.ai`, `app.goat.si`, `pair.goat.si`, `goat2.app`; NOT `docs.goat.si`), control ports (`3873`, `3874`, `3875`, `5733`, `17831`), schemes (`goat2:`, `goat2-dev:`, `goat2-nightly:`), and DOM markers from boot (`index.html` `/theme-boot.js`, `[data-boot-shell]`, `.goat-boot`) through mounted React (`[data-host-shell] [data-host-app]`, `[data-goat2-composer]`, `[data-goat2-timeline-root]`, etc.) with zero overlap with `controlBar.ts` closed shadow root.
- **Lane 2 (`d9155547-9410-4498-ab85-13a491060ac3`, Threat & Caller Auditor)**:
  - Audited all callers of `ipHostPolicy.ts`, `urlGuard.ts`, `debuggerCommandExec.ts`, `broker_allowlist.rs`, and `egress.rs`.
  - Surfaced key bypass vectors: `Page.captureScreenshot` & read-only commands bypassing `guardPage`; cross-origin iframe embedding of GOAT UI; `normalize_secret_origin` returning `None` for plain `http://` private/VPN origins in `broker_allowlist.rs`; `egress.rs` missing `metadata.azure.internal`, `blob:` inner origin checks, and unconditional GOAT control origin blocking when Vault fence is off.
- **Alternatives compared**:
  1. Static-only port/origin blocklist (rejected: misses reverse-proxied/custom-domain GOAT UIs).
  2. Blanket private-IP blocking with manual allowlist (status quo; rejected: breaks seamless localhost/RFC1918/VPN sites in user-connected browsers).
  3. **Chosen**: 3-layer fail-closed self-origin protection (Layer 1 origin/port/metadata policy + Layer 2 isolated-world DOM marker probe with cross-layer origin poisoning + Layer 3 host bridge-scope verification & fail-closed headless DirectCDP egress) while enabling user-reachable localhost/RFC1918/CGNAT/ULA/VPN sites by default in connected browsers.

## Design Decisions
1. **Layer 1 (`ipHostPolicy.ts`, `urlGuard.ts`)**:
   - Preserve exact `IpAddressClass` parity with `network-ranges.json`.
   - Allow user-reachable local/VPN/RFC1918/CGNAT/ULA/internal hosts (`localhost`, `*.localhost`, `127.0.0.0/8`, `::1`, `10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`, `100.64.0.0/10` excl. `100.100.100.200`, `fc00::/7` excl. `fd00:ec2::254`, `.local`, `.ts.net`, `.home.arpa`, `.internal`, `.corp`, `.lan`, `.intranet`, `.vpn`, `.private`, `.localdomain`, single-label intranet names) by default on user-connected browsers.
   - Keep cloud metadata/link-local (`169.254.0.0/16`, `100.100.100.200`, `fe80::/10`, `fd00:ec2::254`, metadata hostnames), unspecified/multicast/reserved/mapped-IPv6 obfuscations, DNS-rebinding of public hostnames, explicit `blockedHosts`, and all GOAT self-origins permanently blocked.
2. **Layer 2 (`debuggerCommandExec.ts`)**:
   - Run an isolated-world DOM marker probe (`__goat2SelfOriginDomProbe`) on `attachTabLockedHelper` and before every CDP command (including `Page.captureScreenshot`, reads, and mutations) whenever `(url, mainLoaderId, navigations)` changes, plus on child OOPIF sessions.
   - Check both DOM markers across main document + same-origin iframes AND `iframe`/`frame` `src` attributes against Layer 1 `isSelfOriginUrl`.
   - Fail closed on detection or probe error (after checking `user_in_control`), immediately poisoning Layer 1 (`urlGuard.addSelfOrigin`) and detaching.
3. **Layer 3 (`broker_allowlist.rs`, `egress.rs`)**:
   - Share canonical GOAT control origin/port/metadata checks from `egress.rs` into `broker_allowlist.rs`.
   - Enforce host bridge-scope verification in `send_cdp_call`, `follow_navigation` (main + child frames, full `http`/`https` tracking), and `may_emit` (dropping screencast/log/console/network/DOM/AX events from self-origin-tainted tabs), plus dynamic registration of custom/proxied self-origins (`GOAT2_WEB_URL`, `GOAT2_DEV_ALLOWED_ORIGINS`, `register_self_control_origin`, and Layer-2 self-origin feedback).
   - Keep headless DirectCDP `egress.rs` fail-closed against cloud metadata IPs (including `metadata.azure.internal`), `blob:` inner origins, private IPs, and all GOAT control origins.

## Verification Proofs
- Pending build & verification runs (will update with exact commands, exit codes, and head SHA).
