# Zero-exfiltration document viewer: second sandbox (2026-12-13)

- **Work class:** C4 (untrusted document rendering, desktop session isolation, network egress)
- **Base:** `origin/goat2` `6b22610466a`
- **Branch:** `goat/d7266377`

## 1. Problem

The Files panel shows workspace and attachment HTML files with `FileDocument` (apps/web/src/components/files/BrowserDocumentFrame.tsx):
an `<iframe sandbox="allow-scripts allow-forms allow-popups allow-downloads">` pointed at the host asset URL, which
answers with `HTML_CSP` (`script-src 'unsafe-inline'`). Since the 2026-12-11 arbitrary-path viewer, any HTML file on disk
can be opened there. The document's own script runs, and these channels still reach the network:

- `new RTCPeerConnection({iceServers:[{urls:"stun:host:port"}]})` (STUN over UDP; CSP has no directive for it);
- `location.href = "http://..."`, `<meta http-equiv="refresh">`, link clicks (the parent's `frame-src` allows http/https);
- `window.open(...)` and `target=_blank` (the frame has `allow-popups`);
- `<link rel="dns-prefetch|preconnect">` (DNS / socket warm-up, not covered by `default-src`).

On desktop the frame also shares the app's default Electron session (cookies, cache, permission state).

## 2. Design

### Shared policy (single source): `packages/goat2-client/src/docViewerSandbox.ts`

- `DOC_VIEWER_CSP` = `default-src 'none'; script-src 'sha256-<bootstrap>'; style-src 'unsafe-inline'; img-src data: blob:;
  media-src data: blob:; font-src data:; connect-src 'none'; worker-src 'none'; child-src 'none'; frame-src 'none';
  object-src 'none'; form-action 'none'; base-uri 'none'; frame-ancestors 'self'` (blueprint, exact).
- `DOC_VIEWER_BOOTSTRAP_SCRIPT` + `DOC_VIEWER_BOOTSTRAP_SHA256` (a test recomputes the hash). Only this script may run.
- `DOC_VIEWER_PERMISSIONS_POLICY` = `camera=(), microphone=(), geolocation=(), interest-cohort=(), browsing-topics=()`;
  `DOC_VIEWER_IFRAME_SANDBOX` = `allow-scripts`; `DOC_VIEWER_IFRAME_ALLOW` (same features as the iframe allow list).
- `buildDocViewerShellHtml()` (static shell: meta CSP, dns-prefetch off, bootstrap) and `buildDocViewerDocument(html)`
  (shell + the document as an inert `<script type="application/json">` payload, `<` escaped).
- Message readers for the frame -> app messages (`goat.docViewer.blocked` {count}, `goat.docViewer.openLink` {href})
  and the console sentinel the desktop guest uses (`goat-doc-viewer:` + JSON).

### Bootstrap (runs inside the opaque-origin viewer, before any document content exists)

1. Freezes `RTCPeerConnection`, `webkitRTCPeerConnection`, `RTCDataChannel`, `navigator.sendBeacon` (and WebSocket,
   EventSource, Worker, SharedWorker, fetch, XMLHttpRequest, window.open) to `undefined` / inert, non-configurable.
2. Counts trusted `securitypolicyviolation` events (every blocked image, font, media, stylesheet, frame, inline script
   or handler) plus elements it strips; reports the running count.
3. Loads the document: from the inert JSON payload (desktop) or from the first `goat.docViewer.load` message from
   `window.parent` (web). Parses with `DOMParser` (inert), removes `script`, `base`, `meta[http-equiv]`,
   `link[rel~=preload|prefetch|preconnect|dns-prefetch|prerender|modulepreload]`, unwraps `noscript`, then adopts head and
   body into the shell. Our meta CSP stays in place.
4. Link clicks (trusted only): fragment links scroll in place; any other link is prevented and sent to the app as an
   open-link request, which goes through the app's normal link flow (user intent, never silent).

### Web second sandbox

- New `DocumentViewerFrame` replaces `FileDocument`: fetches the document text (cap 25 MiB), renders
  `<iframe src="/doc-viewer-shell.html" sandbox="allow-scripts" allow=... referrerpolicy="no-referrer">` and posts the
  text on load. Inline `srcdoc`/`blob:` frames inherit the app's `script-src 'self'` and would block the bootstrap,
  hence a served shell (same pattern as `/live-visual-shell.html`).
- `apps/web/public/doc-viewer-shell.html` is generated from `buildDocViewerShellHtml()` (byte-identity test);
  hosted `_headers` serves it with `DOC_VIEWER_CSP; sandbox allow-scripts` and the Permissions-Policy header; the desktop
  app scheme does the same for that path.
- Badge (9 locales): "Blocked N external resource(s) — offline protection" when the count is above 0.
- `html.render` pages (`HtmlRenderDocument`) keep `HTML_CSP` + the existing egress lockdown: they are agent
  visualizations that need their own script, so a hash-only script policy would switch every one of them off.

### Desktop hard isolation: `apps/desktop/src/security/docViewerIsolation.ts`

- `session.fromPartition("goat2-doc-viewer-isolated")` (no `persist:`), separate from the app session and from every
  `screen.tab()` browser partition.
- The renderer registers the prepared document over trusted IPC and gets `goat2-doc-viewer:<uuid>`; the session's own
  protocol handler serves it from memory with `DOC_VIEWER_CSP; sandbox allow-scripts`, the Permissions-Policy header,
  `no-referrer`, `nosniff`, `no-store`.
- `will-attach-webview` admits that partition only for a document the same window registered, and forces
  `contextIsolation: true, nodeIntegration: false, nodeIntegrationInSubFrames: false, sandbox: true, webSecurity: true,
  allowRunningInsecureContent: false`, no preload, no plugins, no spellcheck, no navigate-on-drop.
- Session: permission request/check/device handlers always deny; downloads cancelled; `webRequest.onBeforeRequest`
  cancels every request except the registered document itself (and `data:`/`blob:`).
- Guest: `setWebRTCIPHandlingPolicy("disable_non_proxied_udp")`, window open denied, navigation away prevented.
- `doc_viewer_blocked_egress_count` per document = network-level cancels + the bootstrap's CSP count (console
  sentinel); main sends `{url, count}` to the owning window; open-link requests are forwarded the same way.
- Browser-tab hooks (guest preload, context menu, preview manager) never touch a document viewer guest.

### Other

- `pdfEngine.ts`: `enableXfa: false` pinned (PDF.js 6.4 has no `isEvalSupported` any more: it compiles no code from
  PDF content, and it only reads the bytes the viewer already fetched).
- No Rust change: `HTML_CSP` and `html_bootstrap.html` stay as they are for html.render; mobile untouched.

## 2a. A-Gate R1 resolutions (REVISE from both reviewers; this section wins over section 2 where they differ)

1. **Desktop render path (grok P0-1).** The Electron renderer mounts `<webview partition="goat2-doc-viewer-isolated"
   src="goat2-doc-viewer://doc/<uuid>">` (no `allowpopups`, no preload). `will-attach-webview` branches on that exact
   partition before the guest-preload assignment: it refuses unless `params.src` is a URL the same window registered,
   deletes `preload`/`preloadURL`/`enableBlinkFeatures`, forces the locked preferences plus `experimentalFeatures:
   false`, `webviewTag: false`, `spellcheck: false`, and refuses `allowpopups`. `did-attach-webview` branches before
   the browser context menu and `prepareWebview`. Windows without `webviewTag` (thread popouts) get `null` from
   `docViewer.open` and use the Web shell (strict CSP second sandbox, default session).
2. **Web handshake (opus P1-1).** Shell URL `/doc-viewer-shell.html#<128-bit nonce>`; the bootstrap posts
   `goat.docViewer.hello {nonce}`; the app posts the document once, to that `contentWindow` only, after a matching hello
   from `event.source === frame.contentWindow`. A second `load` of the frame stops the viewer (`about:blank`, retry).
3. **Scripts are off (opus P1-2).** Recorded as a decision: a document viewer shows, it does not run. Today's viewer
   runs inline script (`HTML_CSP` `script-src 'unsafe-inline'`), so self-contained script reports turn static. With any
   document script the freeze cannot hold (a fresh `about:blank` child frame hands back unfrozen constructors), so the
   guarantee is "no document script", and the freeze plus network cancel are defense in depth. A separate localized
   notice "Scripts are off in this preview" appears when scripts or handlers were removed; the HTML source view in the
   Files panel stays.
4. **Counting (opus P2-4, grok P2-7, P1-5).** `doc_viewer_blocked_egress_count` = distinct blocked external URLs per
   document: CSP violations keyed by blocked URI (`inline`/`eval` excluded; `on*` handlers are stripped), stripped
   elements that point at an external URL (frames, objects, link hints, meta refresh), URL literals of network schemes
   (`http(s)`, `ws(s)`, `stun`, `turn(s)`) inside removed scripts, and on desktop the session's cancels and prevented
   navigations by `webContentsId`. Removed scripts without a network reference only raise the scripts-off notice.
   Desktop accepts a console report only from the guest's main frame, prefix at offset 0, event-object form.
5. **Sanitizer (opus P2-5, grok P1-4).** On the inert `DOMParser` document: remove `script, iframe, frame, frameset,
   object, embed, portal, fencedframe, applet, base, meta[http-equiv]` and every `link` except stylesheets; strip
   `on*`, `ping`, `attributionsrc`, `srcdoc` attributes and `javascript:` URLs; unwrap `noscript` by moving nodes; strip
   again; then append the document's head children after the shell head and swap the body. The shell's meta CSP stays;
   the header CSP (Vite dev, hosted `_headers`, desktop scheme) carries the sandbox. `fetch`/XHR are frozen
   unconditionally (the existing lockdown snippet is not reused).
6. **Desktop routing (opus P2-6, grok P1-6).** `/doc-viewer-shell.html` joins `UNTRUSTED_SANDBOX_SHELL_PATHS`, and
   `contentSecurityPolicyForDesktopPath` answers one policy per shell path.
7. **Electron hardening (opus P2-7, grok P1-3).** Scheme registered privileged before ready (`bypassCSP: false`,
   `corsEnabled: false`, `allowServiceWorkers: false`), handled only on the isolated session. `onBeforeRequest` allows
   only the exact registered document as `mainFrame` and `data:`/`blob:` only for image/media/font; everything else is
   cancelled. Guest `will-navigate`, `will-frame-navigate`, `will-redirect` allow the exact URL only; window open
   denied; display-media and HID/serial/USB/Bluetooth selection denied; downloads cancelled; spellchecker off;
   registrations freed on guest destroy and window close; 64 MiB per document, 128 MiB per window (oldest first).
8. **Size, retry, charset (opus P2-8, P3-11, grok P3-8).** 25 MiB cap with a "too large" state; a failed fetch offers
   retry through `onRetry` (re-signed URL); the asset path decodes as UTF-8 (the host forces it), a `blob:` document
   without a charset is decoded by BOM, then `<meta charset>` prescan, then UTF-8.
9. **Links (opus P3-12).** Trusted `click`/`auxclick` on `a`, `area`, SVG `a` (`href` or `xlink:href`): fragment links
   scroll; absolute `http(s)`/`mailto` go to the app's link flow (frame/webview must hold focus); anything else does
   nothing.
10. **Proof (opus P1-3, grok P0-2).** Every fixture runs over the asset URL (host `HTML_CSP` headers) and a `blob:` URL
    (the hosted Pen path and draft attachments, which never get `HTML_CSP`). Declarative fixtures (image, CSS
    background/@import/@font-face, SVG image, video poster, link icon/stylesheet/preconnect, meta refresh, iframe,
    object) and the blueprint script fixtures (fetch, WebSocket, RTCPeerConnection, sendBeacon, navigation, popup, and
    the combined img+fetch+WS+RTC page) must give 0 TCP and 0 UDP at the trap and a count >= 1. A Node command
    evaluates inside the viewer frame (Playwright) to prove the freeze (`RTCPeerConnection`, `fetch`, `WebSocket`,
    `sendBeacon` undefined), that a load attempted from that world is still blocked and counted, and that the benign
    document's text rendered. RED was recorded before the change (asset path: WebRTC 4 UDP, navigation and meta refresh
    1 TCP each; no counter anywhere); the blob path RED is recorded with the restructured test.
11. **Follow-up (opus P3-13).** html.render keeps the `about:blank` child-frame WebRTC gap; logged here, out of scope.


## 3. Proof plan (RED -> GREEN)

Section 2a.10 is the proof plan. `apps/web/src/components/files/BrowserDocumentFrame.exfil.browser.test.tsx` (real Chromium,
Node-side trap in `apps/web/src/test/exfilTrapCommands.ts`) runs 19 fixtures x 2 deliveries plus the in-frame probe.
Desktop: node:test with fakes for the isolation module and an Electron probe against the real isolated session.

## 4. Audits and verification log

- **A-Gate R1** (codex `anthropic/claude-opus-5-5` xhigh, codex `xai/grok-4.7` xhigh): both REVISE (grok 2 P0; 3 + 4 P1).
  Resolved in section 2a.
- **A-Gate R2:** opus APPROVE (0 P0/P1; P2s taken: script URL literals are not counted, so blocked scripts only raise
  the scripts-off notice and the blueprint's count >= 1 for the img/fetch/WebSocket/RTCPeerConnection set is met by the
  combined fixture; the doc scheme joins the one `registerSchemesAsPrivileged` call; navigation cancels share one
  per-document URL set; the hash parity test spans `_headers`, Vite and Electron). grok REVISE with two P1s, answered:
  (1) the late-load proof is a declarative image load from the viewer world, which CSP blocks and the counter records;
  the frozen APIs stay `undefined` as the blueprint asks and the probe asserts that separately, so no assertion
  depends on a frozen API counting; (2) the Web viewer accepts every message (hello, blocked, openLink) only from
  `event.source === frame.contentWindow`, and the Desktop viewer listens only to its guest's main-frame console. P2s
  taken: privileged scheme flags `standard`, `secure`; fragment clicks keep their default same-document scroll and
  never reach `will-navigate`. A-Gate locked.
- **RED (current `FileDocument`, 6b22610466a):**
  - asset URL (host `HTML_CSP`): webrtc 4 UDP; navigation 1 TCP (`GET /navigate`); meta refresh 1 TCP
    (`GET /refresh`); no blocked count anywhere.
  - `blob:` URL (hosted Pen path, draft attachments): image, css-background, css-import, font-face, svg-image,
    video-poster, link-stylesheet, refresh, iframe, fetch, websocket, beacon, navigation, popup 1 TCP each; webrtc
    4 UDP; combined 3 TCP; no blocked count anywhere.

- **Desktop probe on real Electron 45.5.0** (`node apps/desktop/scripts/doc-viewer-isolation-probe.ts`, hidden window, real
  `goat2-doc-viewer-isolated` session, real `attachPreviewWebviews` gate): six hostile documents (image, CSS @import,
  icon + preconnect, meta refresh, iframe, img + fetch + WebSocket + RTCPeerConnection) gave 0 TCP and 0 UDP at the trap,
  before and after code run inside each guest's own world tried a late image, `file:///etc/hosts`, `goat2://app`, another
  window's document id, WebRTC from an `about:blank` child frame (refused as cross-origin) and a self-navigation (refused
  by the header sandbox before main sees it, so it is not counted). Guest origin `null` (header `sandbox` enforced on the
  custom scheme), document text rendered, every network API `undefined`, all six guests claimed on the isolated session
  (session identity holds), 0 browser-tab hooks, counts reported to the owning window.
- **GREEN** (rebased on `origin/goat2` `ab4dc06082`):
  - `BrowserDocumentFrame.exfil.browser.test.tsx` (real Chromium): 39/39 (19 fixtures x asset and `blob:` delivery,
    each 0 TCP / 0 UDP and the exact blocked count; script fixtures show the scripts-off notice; the combined
    img + fetch + WebSocket + RTCPeerConnection page counts its image; in-frame probe: origin `null`, APIs frozen, a
    late load blocked and counted, text rendered).
  - `@goat2/client`: 250 files / 2387 tests (6 for the policy, hash, shell and readers); typecheck.
  - Web: typecheck; unit `src/docViewer` (session + shell policy parity across public file, `_headers`, Vite, Electron),
    `AttachmentFilePreview.i18n`, `HtmlRenderFrame`, `HtmlRenderVisual.i18n`, `visualizeSecurity`, `liveVisualShell`,
    i18n catalogs (66 + 8 tests).
  - Desktop: typecheck; 187 tests across every touched file (isolation 10, preload bridge, attachMainWindow, ElectronProtocol,
    ipcChannels, startup import graph, 14 preload harnesses, bench gate); `scripts/bundle-main.ts` builds (boot 166.3 KiB,
    the bridge bundled into preload.cjs).
  - `pnpm check:i18n` (9 languages, 0 missing, 0 new hard-coded text), `pnpm check:ratchets` (every ratchet this branch
    can move passes; `host-core-src-lines` 110332 / 110330 is red on `origin/goat2` itself after #5833, with 0 `crates/`
    files in this branch), `pnpm lint:oxlint` on every
    touched path (0 new findings), React Compiler bailouts 0 on the new files, `check-discipline.ts origin/goat2 HEAD` 0.
  - UI evidence: real component through the Vite dev server inside `V1Boundary`, Light and Dark, before/after.
- **NOT RUN:** the full desktop suite on Node 24 (local Node is 22.22; four cancellations in `BrowserSession.test.ts`
  and `stopComputerUse.test.ts` and the updater ASAR/compile-cache tests fail the same way without this change: they
  import nothing it touches); Windows and Linux Electron runs of the probe; `apps/mobile` (untouched).
- **C-Gate R1** (codex `anthropic/claude-opus-5-5` xhigh, codex `xai/grok-4.7` xhigh, full-access):
  - opus REVISE, **P0**: the bootstrap kept any `<link>` whose rel *contained* `stylesheet`. Chromium acts on each
    rel token, and resource hints and prerender run outside CSP, so `<link rel="stylesheet prerender" href=...>` sent a
    full GET (reproduced by the reviewer in Chrome 158; `stylesheet preconnect` / `dns-prefetch` started DNS lookups).
    The trap could not see it: under Playwright's Chromium, prerender and resource hints do not fire even unsandboxed, so
    the multi-token fixtures passed against the bug. **RED:** a structural test that reads the viewed document's links
    from inside the frame kept all six `stylesheet …` variants. **Fix:** only a rel of exactly `stylesheet` stays (rewritten
    to `stylesheet`, `as` / `imagesrcset` / `imagesizes` / `blocking` removed); every other link is removed and,
    when it would fetch, counted. **GREEN:** the structural test (only `["stylesheet"]` left, 6 blocked) plus the
    `stylesheet-prerender` and `stylesheet-hints` trap fixtures over both deliveries, and the Electron probe's
    `stylesheet-rels` document (links `["stylesheet"]`, 0 TCP / 0 UDP). The structural assertion is the load-bearing proof
    for hint-type leaks; the trap stays the proof for every request Chromium does make.
  - P2s taken: `setAttribute` on odd root attributes guarded (the body is always adopted); unclaimed registrations
    released after 60 s; guests bind by the URL their main frame loads (`did-start-navigation`, or `getURL()` at claim)
    and only to a document their own window admitted, instead of first-in first-out; retry keeps the renewed URL; this
    devlog's PDF and cap lines corrected.
  - Electron probe re-run after the binding change: 7/7 guests bound and claimed, every count reported, 0 TCP / 0 UDP.
- **C-Gate R2 (opus):** APPROVE, 0 P0/P1. The reviewer re-ran the R1 P0 in Chrome 158 on the e9eec93ba8 shell with 11 rel
  spellings (case, tab, newline, form feed, NBSP, `alternate stylesheet prerender`, inside `<noscript>`) against a
  loopback trap and unique `*.example.com` hosts: 0 TCP, 0 DNS, while unsandboxed prerender and dns-prefetch controls in
  the same run did leak (so the zeros are real). One click-gated P2, taken before the PR: an SVG `<a href="#x">` whose
  `<set attributeName="href" to="http://...">` retargets it made the bootstrap skip `preventDefault` (it read the fragment)
  and the frame navigated itself on click. **RED:** a trusted Playwright click inside the viewer sent `GET /smil?secret=1`
  to the trap. **Fix:** every `a`/`area` click is prevented, fragments scroll by hand, and `<set>`/`<animate>` that
  target `href`, `xlink:href` or `src` are stripped. **GREEN:** the click test (animated link: no trap hit, no open;
  plain external link: exactly one open through the app's link flow, 0 TCP / 0 UDP, the viewer keeps its document).
- **C-Gate R1 (grok), on the final head 241ad41e10:** APPROVE, 0 P0/P1. Two P2s, fix-forward (left out so the exact head
  both reviewers approved is the one that ships): (1) desktop `blockedTotal` adds the session's refused URLs and the
  bootstrap's count, so one URL both cancelled by the session and blocked by CSP would count twice; carry the URLs in
  the console report and count the union. (2) the bootstrap returns on an untrusted click before `preventDefault`, so a
  script-driven `HTMLAnchorElement.click()` could navigate the frame; unreachable while no document script runs, but
  prevent first, then check `isTrusted`.
- **C-Gate result:** opus APPROVE (R2), grok APPROVE (R1 on the final head). Ready for a PR against `goat2` with no `ci:*`
  labels; merge owned by the coordinator after the `20261213.2` release freeze.
