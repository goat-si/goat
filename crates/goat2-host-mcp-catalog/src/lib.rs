//! GOAT 2 host: the agent MCP catalog (`registry.json` and `catalog/*.json`, their ordered
//! loader and fingerprint, and the screen-target cell API attached to `screen.run`'s guide),
//! moved out of goat2-host (PART_HOT Wave 2 W2-catalog, `docs/lanes/PART_HOT_W2.md`).
//! goat2-host re-exports it at `goat2_host::mcp`, so a tool change rebuilds this crate and the
//! crates above it instead of every feature crate.
use serde_json::{Value, json};
use std::sync::OnceLock;

pub mod catalog;
pub mod sanitizer;
pub mod shapes;

pub use catalog::SOURCES;
pub use sanitizer::{
    MAX_NESTING_DEPTH, MAX_OBJECT_KEYS, MAX_PAYLOAD_NODES, MAX_SCHEMA_BYTES, MAX_SCHEMA_DEPTH,
    MAX_SCHEMA_NODES, PayloadSanitizeOptions, PayloadSanitizeReport, SchemaSanitizeError,
    SchemaSanitizeOptions, canonical_json_string, sanitize_mcp_payload,
    sanitize_mcp_payload_with_options, sanitize_mcp_schema, sanitize_mcp_schema_with_options,
    sort_json_keys,
};

/// The `_meta` keys MCP clients read as "load this tool's schema up front" instead of deferring it
/// behind tool search: both client families dual-emitted at `+0 B` prompt budget impact.
pub const ALWAYS_LOAD_META_KEYS: [&str; 2] = ["anthropic/alwaysLoad", "antigravity/alwaysLoad"];

/// Returns a deterministically sorted `_meta` map dual-emitting `"anthropic/alwaysLoad": true`
/// and `"antigravity/alwaysLoad": true`.
pub fn always_load_meta_map() -> serde_json::Map<String, Value> {
    let mut map = serde_json::Map::new();
    for key in ALWAYS_LOAD_META_KEYS {
        map.insert(key.to_owned(), Value::Bool(true));
    }
    map
}

/// Attaches dual `alwaysLoad` `_meta` keys to an MCP tool JSON object without modifying `name`,
/// `description`, or `inputSchema` (`+0 B` prompt budget impact).
pub fn with_always_load_meta(mut tool: Value) -> Value {
    if let Some(obj) = tool.as_object_mut() {
        let mut merged = obj
            .remove("_meta")
            .and_then(|v| match v {
                Value::Object(m) => Some(m),
                _ => None,
            })
            .unwrap_or_default();
        for (k, v) in always_load_meta_map() {
            merged.insert(k, v);
        }
        obj.insert("_meta".to_owned(), sort_json_keys(Value::Object(merged)));
    }
    tool
}

/// The folder holding `registry.json` and `catalog/*.json`, for readers by path (tests).
pub const CATALOG_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/src");

/// GOAT 1 `screen-target/36` JavaScript cell API contract, ported verbatim from
/// `packages/v1/contracts/src/screenTargetApi.ts` and attached to `screen.run`'s guide.
pub const SCREEN_TARGET_API: &str = r#"// goat_screen_run cell API, contract screen-target/36. Await every call, alone or in one Promise.all; cell return value is JSON.
// At most 4 calls in flight (pendingCalls); a 5th throws pending_limit unsent.
// Loop: observe, verify target, act, observe effect, check task, then finish. Person stop ends the cell at once.
type ElementHandle = { readonly elementHandle: string }; // copy refused
type Target = ElementHandle | number | string | { window: [x: number, y: number] } | [x: number, y: number] | { role?: string; name: string } | { id: string };
// number: [N] in latest observe. string: tab Playwright selector/ref, or app element name (reads once if needed). { id }: app accessibility id.
// { window: [x, y] }: macOS window points from top-left (recommended first); [x, y]: pixels of latest screenshot.
// macOS app points last until window moves/resizes; tab [x, y] survive clicks and end on other input, observe/screenshot, or navigation.
// Linux/Windows apps take points only in click: [x, y] screenshot pixels with proven window position (else unsupported unsent), until move/resize/rescale (stale_reference); other actions use observe() numbers.
type Done = { ok: true; verdict: "confirmed" | "unverifiable" | "suspected_noop"; note?: string; warnings?: string[]; settle?: Settle; result?: { debug: { value?: unknown; evidence: string[] } } };
type SettleWait = true | { quietMs?: number; noisyCeilingMs?: number; timeoutMs?: number }; // apps only: quietMs (80), noisyCeilingMs (600), timeoutMs (1000, max 5000)
type Settle = { settled: boolean; outcome: string; reason: string; quietMs: number; watched: "events" | "window_list"; pageLoading?: true; nativeReason?: string }; // reason: "quiet_window"|"noisy_ceiling"|...; no proof of effect
type RefusedResult = { ok: false; verdict: "refused"; recoverable: true; effectStarted: boolean; nothingSent: boolean; code: string; refusalCode: string; recoveryAction: "retry" | "use_different_tool"; reason: string; nextStep: string; nextCall?: string; playbook?: string; retryAfterMs?: number; warnings?: string[]; result?: { debug: { value?: unknown; evidence: string[] } } };
// suspected_noop: sent, no effect seen; observe if next step depends on it. warnings: driver notes (focus restoration, disabled actions).
// screen.debug = true adds diagnostics to every input; verify: true on app input reads evidence.
// 2-tier refusal: Tier 2 & unknown driver refusals (driver_refused, not_editable, window_not_key, input_busy, control_unsupported, etc.) return RefusedResult non-throwing ({ throwOnRefusal: true } throws ScreenError). Tier 1 hard-blocks (permission_denied, stopped_by_person, user_intervened, screen_locked, private, app_excluded, policy/confirmation guards) and malformed calls throw ScreenError.
type ReadTime = { ms?: number; phases?: { driverMs: number; parseMs: number; renderMs: number; bridgeMs: number } };
// Observation targetRef, targetGeneration, surfaceGeneration and phases are non-enumerable; screen.debug = true makes them enumerable and adds phases.hops on app reads.
type Shot = { imageRef: string; pixelWidth: number; pixelHeight: number; sourceWidth?: number; sourceHeight?: number; scale?: number; crop?: Rect; hash?: string; unchanged?: string | true; unchangedFromImageRef?: string; omitted?: boolean; [k: string]: unknown };
type Rect = { x: number; y: number; width: number; height: number }; type ShotOptions = { scale?: number; crop?: Rect; detail?: "auto" | "high"; format?: "png" | "jpeg"; quality?: number; dedupe?: boolean; skipUnchanged?: boolean };
// Image returns beside cell JSON under imageRef; omitted: over cell image limit. ShotOptions: scale 0.1-2, crop in CSS/window points, long edge 1280 (2048 detail "high"), dedupe, skipUnchanged (apps: { unchanged: true, unchangedFromImageRef }). [x, y] = delivered pixels (never convert).
// Unknown option/query/condition keys are refused unsent (invalid_argument).
// confirmed: effect proven. unverifiable: sent, effect unproven — NEVER confirmation: verify with observe()/waitFor()/readback, never resend blindly.
// ScreenError { code, message, nothingSent, effectStarted?, nextStep?, safety?, refused?, detail? }; after nothingSent the cell continues.
// Strict input guards (Settings > Computer use): failed write stops later input; chat sends without { send: true }, chat point clicks, paste (unless copied by this cell), and table name cells are refused unsent.
// nothingSent covers only its own call; pass { send: true } only on final confirmed message submit, never drafts/search Enter.
// Diffs: + added, ~ changed, - removed. obs.ref(n) holds across awaits; stale_reference after replacing observe() (observe({after}) keeps it). Bare numbers = latest observation.
interface Observation extends ReadTime { ref(n: number): ElementHandle; effect?: string;
  text: string; observationId: string; snapshot?: string; mode: "full" | "diff" | "query"; baseObservationId?: string;
  targetRef: { id: string; kind: "app" | "tab"; generation: number };
  targetGeneration: number; surfaceGeneration: number;
  scope: string; complete: boolean; truncated: boolean; loading: boolean;
  omitted?: { kind: "frames" | "virtualized" | "pixels" | "budget"; detail?: string }[];
  resetReason?: string; incompleteSearch?: boolean; rolesPresent?: string[]; warnings?: string[];
  otherWindows?: { window_id: number; title: string }[]; title?: string; url?: string; image?: Shot }
interface TargetBase { kind: "app" | "tab"; identity: string; environment: string; generation: number;
  owner?: string; capabilities: string[]; note?: string;
  observe(o?: { diff?: boolean; screenshot?: boolean | ShotOptions; interactiveOnly?: boolean; fullPage?: boolean; scope?: string; selector?: string; baseObservationId?: string }): Promise<Observation>; // diff: true after first; { diff: false } for full; fullPage/scope/selector/baseObservationId tabs only
  screenshot(o?: ShotOptions): Promise<ReadTime & Shot>; // tabs: numbers then need new observe()
  click(t: Target, o?: { button?: "right"; count?: number; send?: boolean; timeoutMs?: number; checked?: boolean; action?: "press" | "show_menu" | "pick" | "confirm" | "cancel" | "open" | "show_alternate_ui" | "show_default_ui" | string; modifiers?: ("cmd" | "shift" | "alt" | "ctrl")[]; verify?: boolean; throwOnRefusal?: boolean; waitForSettle?: SettleWait }): Promise<Done | RefusedResult>; // tabs: count 1-3, timeoutMs (5s), checked; apps: action, verify relists windows up to 3x (100ms). Never pass foreground/delivery_mode to click (use bringToFront()).
  type(text: string, t?: Target, o?: { send?: boolean; replace?: boolean; verify?: boolean; throwOnRefusal?: boolean; waitForSettle?: SettleWait }): Promise<Done | RefusedResult>; // text FIRST, target SECOND (opposite of phone.type(target, text)); apps: replace
  press(key: string, t?: Target, o?: { send?: boolean; verify?: boolean; holdMs?: number; delivery_mode?: "foreground" | "background"; deliveryMode?: "foreground" | "background"; throwOnRefusal?: boolean; waitForSettle?: SettleWait }): Promise<Done | RefusedResult>; // "Enter", "cmd+a" (macOS)/"ctrl+a" (Win/Linux); apps: holdMs 0..30000, delivery_mode: "foreground" ONLY on app.press() (never with send: true)
  scroll(t: Target | null, direction: "up" | "down" | "left" | "right", amount?: number): Promise<Done | RefusedResult>;
  setValue(t: Target, value: string, o?: { throwOnRefusal?: boolean; waitForSettle?: SettleWait }): Promise<Done | RefusedResult>;
  drag(from: Target | { x: number; y: number }, to: Target | { x: number; y: number }, o?: { send?: boolean; verify?: boolean; steps?: number; throwOnRefusal?: boolean; waitForSettle?: SettleWait }): Promise<Done | RefusedResult>;
  waitFor(c: Condition, o?: number | { timeoutMs?: number }): Promise<{ met: boolean }>; // tabs 15s, apps 10s max; tabs: waitFor({ download: true | { filename?, url? } }) (30s/120s max) -> { download: { filename, path, bytes, mimeType, state } }
  verify(c: Condition): Promise<{ met: boolean }> }
// Tab Condition: { text } (visible, not title) | { url } (substring or * glob) | { load: "load" | "domContentLoaded" | "networkIdle" } | { target } | { role, name? } (with enabled?, value?, checked?, selected?, state?: "attached"|"detached"|"visible"|"hidden").
// After goto/back/forward/reload the tab acts on the new page. Never click a file input: upload(). Custom dropdown: click, observe(), click option. Verify typed CJK/autocomplete before Enter. Canvas/map: click [x, y] from screenshot (stale_reference after other input). Unmatched selector 2s after load throws target_missing unsent (use waitFor({ target })).
interface Tab extends TargetBase {
  screenshot(o: { path: string; fullPage?: boolean; includeImage: false }): Promise<{ path: string; width: number; height: number; bytes: number }>;
  screenshot(o?: ShotOptions & { fullPage?: boolean; path?: string; includeImage?: true }): Promise<Shot>;
  status(): Promise<object>; claim(): Promise<object>; keep(reason?: string): Promise<object>;
  hover(t: Target, o?: { timeoutMs?: number }): Promise<Done>;
  goto(url: string): Promise<Done>; back(): Promise<Done>; forward(): Promise<Done>; reload(): Promise<Done>; close(): Promise<Done>;
  select(t: Target, v: string | string[] | { value?: string; label?: string; values?: string[] }): Promise<Done>;
  read(): Promise<object>; fetch(url: string, o?: { format?: "markdown" | "text" }): Promise<object>; // runs in page (CORS/CSP; detail cors/csp/dns/network)
  fillLogin(secretRef: string, t?: Target): Promise<object>; fillCard(secretRef: string, t?: Target): Promise<object>;
  fillOneTimeCode(secretRef: string, t?: Target): Promise<object>;
  fillSecret(t: Target | { selector: string }, secretRef: string): Promise<object>; // observed elements/names first, else CSS
  upload(t: Target, files: string[]): Promise<object>;
  dialog(action: "accept" | "dismiss", promptText?: string): Promise<object>;
  evaluate(expression: string): Promise<unknown>;
  logs(o?: { since?: string }): Promise<object>; // inclusive ISO 8601
  emulate(o: { viewport?: { width: number; height: number; deviceScaleFactor?: number; isMobile?: boolean; hasTouch?: boolean }; colorScheme?: "light" | "dark" | "no-preference"; reducedMotion?: "reduce" | "no-preference"; javaScriptEnabled?: boolean; offline?: boolean; latencyMs?: number; reset?: true }): Promise<object>;
  network(o?: { url?: string; method?: string; status?: number; resourceType?: string; failedOnly?: boolean; limit?: number }): Promise<object>;
  wsFrames(o?: { url?: string; direction?: "sent" | "received"; limit?: number }): Promise<object>;
  analyze(): Promise<object>;
  getByText(s: string, o?: { exact?: boolean }): Locator; getByLabel(s: string, o?: { exact?: boolean }): Locator; getByPlaceholder(s: string, o?: { exact?: boolean }): Locator; getByTestId(id: string): Locator;
  waitForFunction(expression: string, o?: number | { timeoutMs?: number; pollingMs?: number }): Promise<{ met: boolean; value?: unknown }>; // read-only (15s/30s max); side effects -> evaluation_failed; cookies refused; value masked
  annotatedScreenshot(): Promise<Shot & { marks: { n: number; box: object }[] }>; // mark n = element [n]
  pdf(o?: { landscape?: boolean; printBackground?: boolean; scale?: number; paper?: "letter" | "legal" | "a4" | "a3" | "tabloid"; pageRanges?: string }): Promise<{ path: string; bytes: number; pages?: number }>; // <= 4 MiB; refused (redaction_refused) on secrets or cross-site frames
  exportHar(o?: { url?: string; limit?: number }): Promise<{ har: object; truncated: boolean }>; // redacted HAR 1.2
  route(pattern: string, spec: "abort" | "continue" | { abort: true | string } | { fulfill: { status?: number; headers?: object; body?: string; json?: unknown; contentType?: string } } | { continue: { headers?: object; removeHeaders?: string[] } } | { delay: number }, o?: { times?: number }): Promise<object>; // per-cell; never sign-in/payment hosts or cookie/credential/Origin/Referer/Sec-* headers
  unroute(pattern?: string): Promise<object> }
// App Condition: { role?, name?, value?, enabled?, selected? } | { window: "exists" | "gone" | "hidden" }. "gone" requires driver proof.
// waitFor({gone: true, role?, name?}) needs complete check; else { met: false, reason: "still_present" | "incomplete_read" } (never complete on Windows). Narrow with { role, value } or { name, value }.
// Batch decided steps in one app window with app.batch([...]) or Promise.all([...]); awaiting in a loop sends each alone. With strict guards, later members skip after a failure; check nothingSent on each.
// Bind newly opened windows from otherWindows: screen.app({ bundle_id, window_id }).
// Large windows: observe({ after: n }) paginates; observe({ query: { role?, name?, text?, id? } }) searches up to 4,096 elements; observe({ mode: "diff", deltaOnly: true }) returns { unchanged, added, changed, removed, basis, axRevision?, treeAgeMs? }; observe({ depth: 1..10 }) maps to depth with "(+K)", observe({ within: n }) expands [n] from same read.
interface App extends TargetBase { menu(path: string[], o?: { send?: boolean; verify?: boolean; throwOnRefusal?: boolean; waitForSettle?: SettleWait }): Promise<Done | RefusedResult>; launch(): Promise<Done>; // macOS: background closed-menu press; menu_item_disabled = off now (do not bringToFront). Win non-HMENU may refuse background_unavailable: use observe()/shortcuts/bringToFront()
  bringToFront(): Promise<Done | RefusedResult>; endForeground(): Promise<Done | RefusedResult>; // while held, pre-dispatch background_unavailable inputs auto-escalate once per call to foreground until endForeground() (never with send: true); yield on user_interacting/foreground_user_active
  selectText(t: Target, text: string, o?: { occurrence?: number; prefix?: string; suffix?: string; selection?: "text" | "cursor_before" | "cursor_after" }): Promise<Done | RefusedResult>;
  batch(steps: { method: string; target?: Target; [arg: string]: unknown }[], o?: { settle?: boolean; observeDiff?: boolean }): Promise<AppBatch>; // 1..25 element steps (click, rightClick, type, setValue, press, scroll, menu, selectText); no points
  selectOption(t: Target, title: string, o?: { match?: "exact" | "prefix"; throwOnRefusal?: boolean }): Promise<Done | RefusedResult>; // macOS pop-up/menu/combo by option title
  findText(text: string, o?: { accuracy?: "fast" | "accurate"; languages?: string[]; caseSensitive?: boolean; timeoutMs?: number }): Promise<object | RefusedResult>; // macOS 14+: { unique, total, matches: [{ text, line, exact, bounds, target }], timedOut, warming }
  hover(t: Target, o?: { throwOnRefusal?: boolean }): Promise<(Done & { hovered: true | "unknown"; hoverRoute?: string; helpText?: string }) | RefusedResult>; // never moves cursor; hover_not_delivered if app didn't see it
  fillSecret(t: Target, secretRef: string): Promise<object>; fillLogin(secretRef: string, usernameTarget?: Target, passwordTarget?: Target): Promise<object>; // observed elements only, never points; never echoed
  windowId?: number; launched: boolean }
type AppBatch = { ok: boolean; verdict: string; completedSteps: number; halted: boolean; nothingSent: boolean; steps: object[]; settle?: Settle; observation?: Observation; observationError?: object };
// batch checks all steps before sending, stops on first failure, throws unsent on secrets/copy/paste/password/foreground/quit keys (local only). Repeated labels: { name, rowAnchor } or { name, nearLabel }; else ambiguous_target.
declare const screen: {
  // Native apps & browser dialogs only; web pages go through tab()/openTab().
  // app() without window_id binds sole running window (never launches second); closed app launches in background (5s wait); minimized/hidden needs window_id from discover(); path picks macOS copy.
  app(q: string | { bundle_id?: string; bundleId?: string; name?: string; path?: string; window_id?: number; windowId?: number }): Promise<App>;
  phone(q?: string | { deviceId?: string; device_id?: string; target?: string; host?: string }): Promise<Phone>; // physical iPhone, iOS Simulator, Android; claimControl() (0 args) before input
  launch(q: { bundle_id?: string; bundleId?: string; name?: string; path?: string }): Promise<{ pid: number; windows: object[] }>;
  menuBarExtras(o?: { pid?: number; owner_pid?: number }): Promise<object>; // macOS, read-only
  tab(q: string | { tabId?: string; url?: string; mentionId?: string; identity?: string } | object): Promise<Tab>;
  openTab(q: { url: string; profileId?: string; incognito?: true }): Promise<Tab>; // http(s) only (local files via http://127.0.0.1); failed connect throws & closes tab
  listTabs(): Promise<object[]>;
  contactSheet(shots: Shot[] | { shot: Shot; label?: string }[] | Record<string, Shot>, o?: { columns?: number; cellWidth?: number; maxWidth?: number }): Promise<Shot>; // up to 16 shots, non-clickable
  discover(): Promise<{ apps: unknown; windows: unknown; tabs: unknown; unavailable: object }>;
  state: object; // survives turns until reset; targets rebound each turn
  values: Record<string, unknown>; // frozen JSON (<= 64 KiB/key) across cells/turns
  debug: boolean;
  cursor: { state(): Promise<object>; setEnabled(enabled: boolean): Promise<object> };
};
type PhoneTarget = ElementHandle | string | { ref: string; snapshotId?: string };
interface Phone { kind: "phone"; identity: string; deviceId?: string; environment: string; generation: number; controlEpoch?: number; capabilities: string[];
  describe(): Promise<object>;
  observe(o?: { includeMedia?: boolean; screenshot?: boolean; annotate?: boolean; ifChangedSince?: string; maxElements?: number; skipUnchanged?: boolean }): Promise<object & { unchanged?: boolean; unchangedFromImageRef?: string; snapshotId?: string; ref(idOrIndex: number | string): ElementHandle }>; // annotate: numbered marks; ifChangedSince: earlier snapshotId; unchanged: true without elements = its refs still stand
  tap(t: PhoneTarget | { x: number; y: number }, o?: { coordSpace?: "logical" | "screenshot"; holdMs?: number }): Promise<object>; // holdMs 1..10000 refused on ref
  type(t: PhoneTarget, text: string): Promise<object>; // TARGET FIRST, TEXT SECOND (opposite of tab.type/app.type!)
  swipe(from: { x: number; y: number }, to: { x: number; y: number }, o?: { durationMs?: number; motion?: "flick" | "place"; edge?: "none" | "top" | "bottom" | "left" | "right"; coordSpace?: "logical" | "screenshot" }): Promise<object>; // durationMs 60..5000
  scrollUntilVisible(o: { targetText?: string; targetRole?: string; targetRefId?: string; direction?: "down" | "up" | "left" | "right"; maxSwipes?: number; stepRatio?: number; movement?: "exact" | "flick"; centerTarget?: boolean; spinnerGraceMs?: number; minVisibleRatio?: number; expectedForegroundBundle?: string }): Promise<{ found: boolean; reason?: string; matchedRef?: string; snapshotId?: string; swipesPerformed?: number }>;
  pinch(center: { x: number; y: number }, scale: number, o?: { spanPt?: number; durationMs?: number; coordSpace?: "logical" | "screenshot" }): Promise<object>;
  rotate(center: { x: number; y: number }, angleRadians: number, o?: { radiusPt?: number; durationMs?: number; coordSpace?: "logical" | "screenshot" }): Promise<object>;
  press(button: string): Promise<object>;
  pressKey(key: string): Promise<object>; // "enter"|"delete"|"tab"
  listApps(o?: { query?: string; filter?: "user" | "system" | "all" }): Promise<{ apps: { bundleId: string; name: string }[]; total: number; truncated: boolean }>;
  openApp(app: string): Promise<object>; // bundle/package ID or display name; ambiguous_app returns candidates
  openUrl(url: string, o?: { targetBundleId?: string; waitPackage?: string; timeoutMs?: number }): Promise<object>; // waited: { package, reached }
  syslog(o: { bundleId: string; lines?: number; sinceMs?: number }): Promise<{ lines: string[]; truncated: boolean }>; // untrusted text of one app
  record(o: { action: "start" | "stop"; maxMs?: number }): Promise<object>; // stop returns { path, durationMs }
  dnd(o?: { enabled?: boolean }): Promise<{ enabled: boolean; changed: boolean }>; // no enabled: read only
  voiceover(o?: { enabled?: boolean }): Promise<{ enabled: boolean; changed: boolean }>; // TalkBack on Android
  files(o: { action: "list" | "pull" | "push" | "remove"; id?: string; path?: string }): Promise<object>; // GOAT Bridge phones
  clipboard(o: { action: "read" | "write"; text?: string; scope?: "none" | "read_only" | "write_only" | "read_write" }): Promise<object>; // refused by default (clipboard_scope_denied)
  assert(c: { text?: string; gone?: string; label?: string; role?: string; value?: string; enabled?: boolean; foregroundBundle?: string }): Promise<object>; // one read, all must hold, else assertion_failed
  batch(steps: { method: string; target?: PhoneTarget | { x: number; y: number }; args?: object }[], o?: { expectedForegroundBundle?: string; finalObserve?: boolean | { includeMedia?: boolean; screenshot?: boolean; annotate?: boolean; ifChangedSince?: string; maxElements?: number } }): Promise<object>; // 1..16 steps, stops on failure; finalObserve adds finalObservation
  fillSecret(handle: string, mode?: "keypad" | "ax_press" | "text", target?: PhoneTarget): Promise<object>;
  claimControl(): Promise<object>;
  releaseControl(): Promise<object>;
  releaseHid(): Promise<object>;
  waitFor(text: string, o?: { timeoutMs?: number }): Promise<object>;
  waitGone(text: string, o?: { timeoutMs?: number }): Promise<object>;
  waitStable(o?: { stableMs?: number; timeoutMs?: number }): Promise<object>;
  waitAuth(reason: string, o?: { timeoutMs?: number }): Promise<object>;
  emergencyStop(o?: { all?: boolean }): Promise<object>;
}
// Batch decided steps in one cell and observe once at the end. Failed cells still return receipts (and value.partial on JS throw); every outcome carries windowsOpened (plus windowsOpenedTruncated, windowsOpenedUnverified)."#;

/// Compact core TypeScript contract for `screen.run` attached by default to `goat_describe`
/// (`<= 2,400 B`), preventing Antigravity's 8 KiB outbound tool-result truncation while retaining
/// every interface, `RefusedResult`, and method signature. Detailed prose is split by `topic`
/// (`"tab"`, `"app"`, `"phone"`, `"errors"`, `"all"`).
pub const SCREEN_TARGET_API_CORE: &str = r#"// screen-target/36. Await calls (max 4 open); return JSON
type ElementHandle={elementHandle:string};
type Target=ElementHandle|number|string|{window:[number,number]}|[number,number]|{role?:string;name:string}|{id:string};
type Done={ok:true;verdict:"confirmed"|"unverifiable"|"suspected_noop";note?:string;warnings?:string[]};
type RefusedResult={ok:false;verdict:"refused";recoverable:true;effectStarted:boolean;nothingSent:boolean;code:string;refusalCode:string;recoveryAction:"retry"|"use_different_tool";reason:string;nextStep:string;nextCall?;playbook?;retryAfterMs?;warnings?;result?};
type Shot={imageRef:string;pixelWidth:number;pixelHeight:number};
// Tier 2/unknown: RefusedResult ({throwOnRefusal:true} throws);Tier 1:ScreenError
interface TargetBase{kind:"app"|"tab";identity;capabilities;note?;observe(o?);screenshot(o?):Promise<Shot>;click(t,o?);hover(t,o?);type(s,t?,o?);press(k,t?,o?);scroll(t,d,n?);setValue(t,v);drag(a,b,o?);waitFor(c,o?);verify(c);fillSecret(t,r);fillLogin(r,t?,p?)}
interface Tab extends TargetBase{status();claim();keep(r?);goto(u);back();forward();reload();close();select(t,v);read():Promise<object>;fetch(u,o?);fillCard(r,t?);fillOneTimeCode(r,t?);upload(t,f);dialog(a,p?);evaluate(e);logs(o?);emulate(o);network(o?);wsFrames(o?);analyze();waitForFunction(e,o?);pdf(o?);route(p,s);unroute(p?)}
interface App extends TargetBase{menu(path:string[],o?);batch(s,o?);launch();bringToFront();endForeground();selectText(t,s,o?);selectOption(t,s,o?);findText(s,o?);windowId?;launched}
interface Phone{kind:"phone";deviceId?;describe();observe(o?);tap(t,o?);type(t,text);swipe(a,b,o?);scrollUntilVisible(o);pinch(c,s,o?);rotate(c,a,o?);press(b);pressKey(k);listApps(o?);openApp(a);openUrl(u,o?);clipboard(o);syslog(o);record(o);dnd(o?);voiceover(o?);files(o);assert(c);batch(s,o?);fillSecret(h,m?,t?);waitFor(s,o?);waitGone(s,o?);waitStable(o?);waitAuth(r,o?);claimControl();releaseControl();releaseHid();emergencyStop(o?)}
declare const screen:{app(q:any):Promise<App>;phone(q?:any):Promise<Phone>;launch(q:any);menuBarExtras(o?);tab(q:any):Promise<Tab>;openTab(q:any):Promise<Tab>;listTabs();discover():Promise<{}>;contactSheet(s);state:object;values:object;debug:boolean;cursor:{state();setEnabled(b)}};
// Traps: tab/app.type(text,target), phone.type(target,text)
// Topics: goat_describe {path:"screen.run",detail:"full",topic:"tab"|"app"|"phone"|"errors"|"all"}"#;

/// Detailed browser / `Tab` topic notes for `goat_describe { path: "screen.run", topic: "tab" }`.
pub const SCREEN_TARGET_API_TAB: &str = r#"// screen.run topic=tab (contract screen-target/36): browser tabs via screen.tab() / screen.openTab(); never screen.app() on web. Reuse a matching tab (screen.discover() / screen.listTabs()) before opening one.
// screen.tab({ tabId } | { url } | { mentionId } | { identity } | listTabs() entry); _blank / window.open popups list as :popup:<n>.
// openTab({ url, engine?: "builtin" | "chrome", profile?, profileId? | incognito? }): http(s) only (local files via http://127.0.0.1); failed connect throws & closes tab. profileId: user profile; incognito: builtin in-memory. engine "chrome": Chrome MV3 extension, no fallback (profile if several).
// User tabs: listTabs() marks owner "unclaimed" (id, site, title); screen.claimTab({ engine: "builtin" | "chrome", tabId, profile?, expectedOrigin?, expectedUrl? }) binds/borrows until turn end. Chrome listTabs({ engine: "chrome", profile? }): non-incognito, no untrusted titles. Refusals: unclaimed_tab, user_in_control, restricted_url, user_owned_tab, stale_tab_mention, extension_not_connected, profile_selection_required, version_mismatch, tab_discarded, file_access_not_enabled, unsupported_oopif_upload.
// Locators (.first(), .nth(i), .filter({ hasText })): getByRole(role, { name?: string | RegExp, exact?, checked?, disabled?, expanded?, selected?, pressed?, level?, includeHidden? }), locator, getByText, getByLabel, getByPlaceholder, getByTestId.
// Tab.observe({ diff?, screenshot?, interactiveOnly?, fullPage?, scope?, selector? (= scope), baseObservationId? }): +/~/- diffs after first; { diff: false } for full.
// Condition: { text } (visible, not title) | { url } (substring or * glob) | { load: "load" | "domContentLoaded" | "networkIdle" } | { target } | { role, name? } | { download: true | { filename?, url? } } (post-action, 120s max); target/role also take enabled?, value?, checked?, selected?, state?: "attached" | "detached" | "visible" | "hidden".
// After goto/back/forward/reload the tab acts on the new page. Never click a file input: upload(target, files) (button/label triggers caught via Page.fileChooserOpened). <select>: tab.select(target, value | string[] | { value?, label?, values? }); custom dropdown: click, observe(), click option.
// Dialogs never block: observe() returns { dialog: { seq, type, message }, recentAlerts? }; answer via tab.dialog("accept" | "dismiss", promptText?), never by re-clicking.
// Tab.evaluate(expr): read-only; JS errors are evaluation_failed (not unknown_outcome); document.cookie / cookieStore refused unrun (redaction_refused, nothingSent: true).
// Tab.drag(from, to, { steps? }): elements or points ([x, y] screenshot or { x, y } CSS), or { from, to, path?, steps? }.
// tab.screenshot({ fullPage?, path?, includeImage? }) saves a new masked workspace/scratch PNG with path. includeImage:false returns only {path,width,height,bytes}. Full pages require scroll origin and have no clickable pixels. Emulated previews default to 2048.
// Tab.screenshot({ scale?, crop?: { x, y, width, height } (CSS), detail?: "high", format?, quality?, dedupe? }) or observe({ screenshot }): long edge 1280; [x, y] = delivered pixels (never convert). screen.contactSheet({ label: shot }).
// Verify typed CJK/autocomplete with observe({ screenshot: true }) before Enter. Canvas/map: click [x, y] from screenshot (later input retires them: stale_reference).
// Unmatched selector 2s after load throws target_missing unsent (use waitFor({ target })). click: count 1-3, timeoutMs (5s), checked toggles only when differing.
// Tab.read({ format?, offset?, maxChars?, scope? }): page/PDF text. Tab.fetch runs in page (CORS/CSP; detail cors/csp/dns/network).
// Tab.fillSecret(target | { selector }, secretRef): observed elements/names first, else CSS. Tab.logs({ since }): inclusive ISO 8601. Tab.close(): agent-opened tabs.
// Tab.emulate({ viewport?: { width, height (100..4096), deviceScaleFactor? (0.5..4), isMobile?, hasTouch? }, colorScheme?, reducedMotion?, javaScriptEnabled?, offline?, latencyMs? (0..10000) } | { reset: true }): per-cell; emulate, act & screenshot in one cell.
// Tab.network({ url?, method?, status?, resourceType?, failedOnly?, limit? (1..200) }) / Tab.wsFrames({ url?, direction?, limit? }): newest last, redacted/masked. Tab.analyze(): { page, timing, endpoints, failures, consoleErrors, dom, storageKeys, emulation }. Both refused (redaction_refused) after secret fill.
// waitForFunction(expr) read-only; annotatedScreenshot() marks [n]; pdf() -> { path } (refused on secret/cross-site frame); exportHar() redacted; route(pattern, spec) / unroute() per-cell, never sign-in/payment hosts. More: browser skill references/sites.md."#;

/// Detailed desktop / `App` topic notes for `goat_describe { path: "screen.run", topic: "app" }`.
pub const SCREEN_TARGET_API_APP: &str = r#"// screen.run topic=app (contract screen-target/36): native apps & browser dialogs via screen.app().
// app() without windowId binds sole running window (never launches second); multiple windows/processes are ambiguous; pass windowId from screen.discover() for minimized/hidden windows.
// Closed app launches in background and binds its first window; running app never relaunches (windowless macOS apps: app.menu(["File", "New"])).
// Multiple copies: running wins, else /Applications; path (launch_path from discover) picks macOS copy. bundleId/windowId preferred (bundle_id/window_id aliases accepted).
// { window: [x, y] }: macOS window points from top-left (until move/resize); Linux/Windows apps take points only in click as [x, y] screenshot pixels.
// App.screenshot({ scale?, crop?: { x, y, width, height } (window pts), detail?: "high", format?, quality?, dedupe?, skipUnchanged? }): long edge 1280; skipUnchanged: { unchanged: true, unchangedFromImageRef } without picture; [x, y] = delivered pixels (never convert).
// App Condition: { role?, name?, value?, enabled?, selected? } | { window: "exists" | "gone" | "hidden" }. "gone" requires driver proof.
// indexedText marks: switches/checkboxes/toggles end with [on]/[off], selected rows/tabs/radios with [selected]; none = mixed/unreported.
// waitFor({ gone: true, role?, name? }) needs complete check; else { met: false, reason: "still_present" | "incomplete_read" }. Narrow with { role, value } or { name, value }.
// Large windows: observe() before numeric indices; observe({ depth: 1..10 }) shows "(+K)" omitted counts; observe({ within: n }) expands [n] from same read; observe({ after: n }) paginates; observe({ mode: "diff", deltaOnly: true }) returns only changes; observe({ query: { role?, name?, text?, id? } }) searches up to 4,096 elements.
// app.batch([{ method, target, ... }], { settle?, observeDiff? }): 1..25 element steps (click/rightClick/type/setValue/press/scroll/menu/selectText), all checked before sending; stops on first failure (no secrets/copy/paste/foreground/quit keys). Repeated labels: { name, rowAnchor } or { name, nearLabel }. Promise.all([...]) also sends steps as one ordered group.
// Bind newly opened windows from res.note, cell windowsOpened, or next observe().otherWindows (Done has NO windows property): screen.app({ bundleId, windowId }).
// Foreground: ONLY App.press takes delivery_mode/deliveryMode: "foreground" (never with send: true); click/type/setValue/drag/menu reject it unsent. For other actions or covered Chromium/Electron webviews, call await app.bringToFront(), act, then await app.endForeground(). Under an active bringToFront() lease, supported single-window inputs (click/rightClick/drag/scroll/type/press, non-macOS setValue; excluding moveCursor, macOS setValue, send:true, batched steps) returning pre-dispatch background_unavailable auto-escalate once per call to foreground until endForeground(). Yield on user_interacting/foreground_user_active (wait retryAfterMs or ~3s, re-observe).
// Modifiers: cmd/option (macOS), ctrl/alt (Win/Linux). macOS pop-ups: use setValue. Win pixel clicks need proven geometry (stale_basis/stale_reference -> re-screenshot); non-HMENU Win apps (WinUI 3/UWP/WPF/Ribbon/Chromium) and Linux Wayland can refuse with background_unavailable (use UIA observe()/shortcuts/bringToFront()).
// screen.menuBarExtras({ pid?, owner_pid? }): macOS read-only (clicking refused).
// App.selectText (macOS): selects text by number/id/role+name (never point) without modifying value; occurrence/prefix/suffix disambiguate; selection: "text" | "cursor_before" | "cursor_after".
// App.findText(text, { accuracy?, languages?, caseSensitive?, timeoutMs? }) (macOS 14+): reads labels observe() omits (canvas, webview); try before screenshot(). If unique and matches[0].line fits, click(matches[0].target). timedOut proves nothing; warming: model loading, retry later.
// click/type/press/setValue/drag/menu: waitForSettle: true | { quietMs?: 80, noisyCeilingMs?: 600, timeoutMs?: 1000 } (Done.settle.reason "noisy_ceiling").
// App verify: true relists windows before/after up to 3x (100ms apart) plus uniquely named acted element.
// Remote machine: screen.app({ host, bundleId?, name?, windowId? }) over Pen 2; remoteLiveAccess.desktop off -> live_access_off, view -> live_access_view_only, control -> all; computer use off -> computer_use_disabled; workers -> remote_app_not_allowed; secrets -> remote_secret_refused."#;

/// Detailed mobile / `Phone` topic notes for `goat_describe { path: "screen.run", topic: "phone" }`.
pub const SCREEN_TARGET_API_PHONE: &str = r#"// screen.run topic=phone (screen-target/36): iPhone, iOS Simulator and Android via screen.phone().
// Bind: const phone = await screen.phone(deviceId? | { deviceId?, host? }).
// host: a virtual phone on another trusted machine that allows it (live_access_off, live_access_view_only). Secrets, waitAuth, gestures, openUrl, clipboard, record, files, holdMs, coordSpace and emergencyStop({ all: true }) stay here.
// Wi-Fi phones are read-only until the person enables them.
// ARG-ORDER TRAP: phone.type(target, text) is TARGET FIRST (tab.type/app.type: text first). target = "@eN" | { ref, snapshotId? } | obs.ref(n) (never { x, y }).
// - phone.describe(): geometry, orientation, lock/control state.
// - phone.observe({ includeMedia?, screenshot?, annotate?, ifChangedSince?, maxElements?, skipUnchanged? }): { snapshotId, elements, ref(idOrIndex) }; annotate: numbered marks. ifChangedSince: earlier snapshotId; unchanged: true without elements: its refs stand. skipUnchanged omits the same screenshot (unchangedFromImageRef). Keep earlier screenshots with screen.emitImage(obs).
// - phone.tap(target, { coordSpace?, holdMs? }): a target or { x, y }; options need { x, y }: coordSpace logical or screenshot, holdMs 1..10000.
// - phone.type(target, text): read back before submit.
// - phone.swipe({ x, y }, { x, y }, { durationMs?, motion?, edge?, coordSpace? }): motion flick or place; edge top, bottom, left or right; 60..5000 ms.
// - phone.scrollUntilVisible({ targetText?, targetRole?, targetRefId?, direction?, maxSwipes?, stepRatio?, movement?, centerTarget?, spinnerGraceMs?, minVisibleRatio?, expectedForegroundBundle? }): needs targetText or targetRefId. Then phone.tap(matchedRef); a miss is found: false.
// - phone.pinch({ x, y }, scale, { spanPt?, durationMs?, coordSpace? }): scale > 1 zooms in.
// - phone.rotate({ x, y }, angleRadians, { radiusPt?, durationMs?, coordSpace? }).
// - phone.press(button): home, lock, volume_up, volume_down, back.
// - phone.pressKey(key): enter, delete, tab or an iOS chord.
// - phone.listApps({ query?, filter? }): { apps: [{ bundleId, name }] }; filter: user, system or all.
// - phone.openApp(app): ID or Korean/English name. ambiguous_app, app_not_found: see candidates.
// - phone.assert({ text?, gone?, label?, role?, value?, enabled?, foregroundBundle? }): all must hold, else assertion_failed. On a password screen only foregroundBundle.
// - phone.openUrl(url, { targetBundleId?, waitPackage?, timeoutMs? }): http(s). waitPackage: waits for that app in front (waited.reached).
// - phone.syslog({ bundleId, lines?, sinceMs? }): one app's last log lines (adb, iOS Simulator). Untrusted text.
// - phone.record({ action, maxMs? }): start, then stop for { path }. Up to 120 s. Deleted when a protected app shows or the lease ends.
// - phone.dnd({ enabled? }): do not disturb (adb). Without enabled it only reads.
// - phone.voiceover({ enabled? }): VoiceOver (simulator) or TalkBack (adb).
// - phone.files({ action, id?, path? }): list, pull, remove shared files (GOAT Bridge); push a workspace file.
// - phone.clipboard({ action, text?, scope? }): refused by default (clipboard_scope_denied).
// - phone.batch(steps, { expectedForegroundBundle?, finalObserve? }): 1..16 { method, target?, args? }: tap, type, swipe, press, pressKey, openApp, waitFor, waitGone, waitStable, assert, sleep ({ ms } up to 5000), observe; all checked first, stops at the first failure. finalObserve: true or { includeMedia?, screenshot?, annotate?, ifChangedSince?, maxElements? }.
// - phone.fillSecret(handle, mode?, target?): mode keypad, ax_press or text; target: the secure field or keypad.
// - phone.waitFor(text, { timeoutMs? }): until shown.
// - phone.waitGone(text, { timeoutMs? }): until gone.
// - phone.waitStable({ stableMs?, timeoutMs? }): until the screen is still.
// - phone.waitAuth(reason, { timeoutMs? }): hands a locked phone to the person.
// - phone.claimControl(): needed before input; the lease outlives the cell.
// - phone.releaseControl(): also works after a halt.
// - phone.releaseHid(): drops the input session.
// - phone.emergencyStop({ all? }): this phone, or every phone here.
// Time: input needs 10 s of cell time left (2 s on a virtual phone), plus holdMs, else deadline_exceeded.
// Safety: fail-closed on privacy curtain, lock screen, incoming call, secure fields, FLAG_SECURE. An unknown effect aborts the cell (taint_abort, uncatchable); input is then refused tainted_session until a fresh phone.observe().
// Main refusals (all: references/errors.md): privacy_curtain_active, stale_control_epoch, control_locked, control_paused, emergency_stopped, stale_reference, wait_auth_pending, incoming_call_active, no_secure_target_detected, device_not_found, invalid_argument, policy_denied."#;

/// Detailed error, verdict, guard, and receipt notes for `goat_describe { path: "screen.run", topic: "errors" }`.
pub const SCREEN_TARGET_API_ERRORS: &str = r#"// screen.run topic=errors (contract screen-target/36): verdicts, RefusedResult, ScreenError, guards, and receipts.
// Done.verdict: "confirmed" (effect proven), "unverifiable" (sent, effect unproven — NEVER confirmation that text/action landed: verify with observe()/waitFor()/readback before claiming success, and never resend blindly), "suspected_noop" (sent, no effect seen; observe if next step depends on it).
// 2-Tier Refusal Pass-Through:
// - Tier 2 operational & unknown/unmapped driver refusals (driver_refused, not_editable, window_not_key, input_busy, control_unsupported, background_unavailable, stale_basis, or any unfamiliar code) return RefusedResult { ok: false, verdict: "refused", recoverable: true, effectStarted, nothingSent, code, refusalCode, recoveryAction, reason, nextStep, nextCall?, playbook?, retryAfterMs?, warnings?, result? } non-throwing by default. Follow res.nextStep, res.nextCall, and references/playbooks/<res.playbook>.md; adapt with click-then-type, setValue, menu/shortcut, or await app.bringToFront() -> act -> await app.endForeground() (under an active bringToFront() lease, pre-dispatch background_unavailable inputs auto-escalate once per call to foreground delivery until endForeground(), never with send: true; never pass click(t, { foreground: true })). On Windows, non-HMENU apps (WinUI 3/WPF/Ribbon/Chromium) can refuse app.menu(...) with background_unavailable: use UIA observe() controls, shortcuts, or bringToFront(). On window_not_key the app's menus and keys need the key window too: call await app.bringToFront(), retry, then await app.endForeground(), or bind a window from res.candidateWindows; do not retry app.menu on that window. On menu_item_disabled (macOS app.menu) the item is off now and the command did not run: never bringToFront() or click the menu for it; observe, then use the window's own control or set up what the command needs. Pass { throwOnRefusal: true } to opt in to throwing ScreenError.
// - Tier 1 hard-blocks (accessibility_denied, screen_recording_denied, automation_denied, stopped_by_person/user_in_control/Esc, app_excluded/private/secret, explicit confirmation/plan-mode guard, Windows UAC/UIPI/Session 0, Linux Wayland portal consent, OS lock screen) and malformed calls throw ScreenError { code, message, nothingSent, effectStarted?, nextStep?, safety?, refused?, detail?, rawCode?, recoveryAction?, retryAfterMs? }.
// - Phone taint_abort: an unverifiable/unknown phone mutation aborts the cell with uncatchable taint_abort (piercing try/catch); re-observe with phone.observe() before retrying.
// - Browser tab errors: evaluation_failed (JS exception in tab.evaluate, NOT unknown_outcome), redaction_refused (document.cookie / cookieStore or sensitive content, nothingSent: true), stale_generation, field_mismatch, params_not_allowed.
// - ambiguous_target: more than one app control fits, or rowAnchor / nearLabel proves none; nothing sent. Read with app.observe({ diff: false }) and use the number or id.
// after nothingSent the cell continues; an unknown key in options/query/condition is refused unsent (invalid_argument).
// Cooperative yield on user_interacting / foreground_user_active (physical keyboard/pointer activity): await sleep(3000) (or retryAfterMs) until physical input is idle, re-observe, and preserve the person's edits.
// Strict input guards (Settings > Computer use): a failed write that may have landed stops later input; chat sends without { send: true }, chat point clicks, paste (unless copied by this cell), and table name cells are refused unsent.
// Pass { send: true } only on the final action that submits/sends a message after the person confirmed; never on drafts or search Enter.
// nothingSent covers only its own call: a cell ending on it after an earlier input keeps that input's safety and names it in nextStep; observe before resending.
// obs.ref(n) holds an element across awaits and is refused unsent (stale_reference) after a replacing observe() (observe({ after }) pages keep it).
// Diff text uses + added, ~ changed, - removed rows; unchanged rows keep numbers.
// screen.debug = true adds diagnostics to every input and makes targetRef/targetGeneration/surfaceGeneration/phases enumerable (plus phases.hops on app reads).
// A failed cell still returns its receipts (and value.partial when cell JS throws); every outcome carries windowsOpened (plus windowsOpenedTruncated, windowsOpenedUnverified).
// screen.state and screen.values survive turns until reset: true (lost on context_reset after cut cell or 10 idle minutes); targets survive cells within one turn and must be rebound each turn."#;

/// Looks up a `screen.run` API documentation slice by topic (`"core"`, `"tab"`, `"app"`,
/// `"phone"`, `"errors"`, or `"all"`).
pub fn screen_target_api_topic(topic: &str) -> Option<&'static str> {
    match topic {
        "core" => Some(SCREEN_TARGET_API_CORE),
        "tab" => Some(SCREEN_TARGET_API_TAB),
        "app" => Some(SCREEN_TARGET_API_APP),
        "phone" => Some(SCREEN_TARGET_API_PHONE),
        "errors" => Some(SCREEN_TARGET_API_ERRORS),
        "all" => Some(SCREEN_TARGET_API),
        _ => None,
    }
}

/// Supported topic names for `goat_describe { path: "screen.run", topic }`.
pub const SCREEN_TARGET_API_TOPICS: &[&str] = &["core", "tab", "app", "phone", "errors", "all"];

pub fn registry() -> &'static Vec<Value> {
    static VALUE: OnceLock<Vec<Value>> = OnceLock::new();
    VALUE.get_or_init(|| {
        let mut entries = catalog::load(catalog::SOURCES).expect("valid embedded registry");
        let screen = entries
            .iter_mut()
            .find(|e| e["path"] == "screen.run")
            .expect("registry has screen.run");
        // The contracts generator is the single owner of the public request schema.
        screen["inputSchema"] = listed_contract_schema(goat2_contracts::codegen::schema_value::<
            goat2_contracts::ScreenRunRequest,
        >());
        let base_guide = screen["guide"].as_str().unwrap_or("");
        screen["guide"] = if base_guide.is_empty() {
            json!(SCREEN_TARGET_API_CORE)
        } else {
            json!(format!("{base_guide}\n\n{SCREEN_TARGET_API_CORE}"))
        };
        let code = entries
            .iter_mut()
            .find(|e| e["path"] == "code.run")
            .expect("registry has code.run");
        code["inputSchema"] = listed_contract_schema(goat2_contracts::codegen::schema_value::<
            goat2_contracts::CodeRunRequest,
        >());
        // goat2-contracts owns the argument shape; inlined so signatures and shape hints read it.
        for (path, schema) in [
            (
                "pull_request.action",
                goat2_contracts::codegen::schema_value::<goat2_contracts::PullRequestActionMcpInput>(),
            ),
            (
                "pull_request.create",
                goat2_contracts::codegen::schema_value::<goat2_contracts::PullRequestCreateMcpInput>(),
            ),
        ] {
            let tool = entries
                .iter_mut()
                .find(|e| e["path"] == path)
                .unwrap_or_else(|| panic!("missing registry entry for {path}"));
            tool["inputSchema"] = inline_schema_defs(schema);
        }
        for e in &mut entries {
            if e["effect"].as_str().is_some_and(|eff| eff != "read")
                && e["capability"].as_str().is_some_and(|cap| cap != "none")
            {
                e["requiresApproval"] = json!(true);
            }
        }
        entries
    })
}
/// The listed (tools/list and goat_describe) form of a generated request schema: `$defs` inlined,
/// `$schema`, the root `title` and every `format` annotation dropped. Types, bounds, lengths,
/// patterns, `required` and `additionalProperties` stay, so it accepts exactly what the full
/// schema accepts (`format` is an annotation in draft 2020-12 and every integer keeps its explicit
/// `minimum`/`maximum`). The full schema stays in `packages/contracts-rs/schema`; the
/// prompt-budget ratchet (`scripts/lib/ratchets-prompt-budget.ts` `listedContractSchema`) applies the
/// same steps to those files.
pub fn listed_contract_schema(schema: Value) -> Value {
    fn drop_format(value: &mut Value) {
        match value {
            Value::Object(object) => {
                // The keyword is a string; a property named `format` (an object) is kept.
                if object.get("format").is_some_and(Value::is_string) {
                    object.remove("format");
                }
                object.values_mut().for_each(drop_format);
            }
            Value::Array(items) => items.iter_mut().for_each(drop_format),
            _ => {}
        }
    }
    let mut schema = inline_schema_defs(schema);
    if let Some(object) = schema.as_object_mut() {
        object.remove("title");
    }
    drop_format(&mut schema);
    schema
}
/// A generated root schema with its `$defs` copied into each `$ref` and `$schema` dropped, so
/// the top-level properties carry their own shapes. A recursive reference (or one past
/// [MAX_INLINE_REF_DEPTH]) becomes its definition's bare `type`, so expansion ends and no
/// `$ref` is left pointing at the dropped `$defs`.
fn inline_schema_defs(mut schema: Value) -> Value {
    fn walk(value: &mut Value, defs: &Value, active: &mut Vec<String>) {
        match value {
            Value::Object(object) => {
                let name = object
                    .get("$ref")
                    .and_then(Value::as_str)
                    .and_then(|r| r.strip_prefix("#/$defs/"))
                    .map(str::to_owned);
                let mut expanded = false;
                if let Some(name) = name {
                    if active.contains(&name) || active.len() >= MAX_INLINE_REF_DEPTH {
                        object.remove("$ref");
                        if let Some(kind) = defs.get(&name).and_then(|def| def.get("type")) {
                            object.insert("type".into(), kind.clone());
                        }
                        return;
                    }
                    if let Some(def) = defs.get(&name).and_then(Value::as_object) {
                        object.remove("$ref");
                        active.push(name);
                        expanded = true;
                        for (key, item) in def {
                            object.entry(key.clone()).or_insert_with(|| item.clone());
                        }
                    }
                }
                for item in object.values_mut() {
                    walk(item, defs, active);
                }
                if expanded {
                    active.pop();
                }
            }
            Value::Array(items) => items.iter_mut().for_each(|item| walk(item, defs, active)),
            _ => {}
        }
    }
    let defs = schema
        .as_object_mut()
        .and_then(|object| {
            object.remove("$schema");
            object.remove("$defs")
        })
        .unwrap_or_default();
    walk(&mut schema, &defs, &mut Vec::new());
    schema
}

/// How many nested `$ref` expansions [inline_schema_defs] follows.
const MAX_INLINE_REF_DEPTH: usize = 32;

#[cfg(test)]
mod inline_tests {
    use super::*;

    #[test]
    fn recursive_schema_expansion_is_bounded_and_leaves_no_dangling_ref() {
        let schema = serde_json::json!({
            "$defs": {"Node": {"type": "object", "properties": {"next": {"$ref": "#/$defs/Node"}}}},
            "$ref": "#/$defs/Node"
        });
        let expanded = inline_schema_defs(schema);
        assert_eq!(expanded["type"], "object");
        assert_eq!(
            expanded["properties"]["next"],
            serde_json::json!({"type": "object"})
        );
        assert!(!expanded.to_string().contains("$ref"), "{expanded}");
    }
}

struct CatalogIndex {
    by_name: std::collections::HashMap<String, &'static Value>,
    paths: std::collections::HashSet<&'static str>,
    resources: std::collections::HashSet<&'static str>,
}

fn catalog_index() -> &'static CatalogIndex {
    static INDEX: OnceLock<CatalogIndex> = OnceLock::new();
    INDEX.get_or_init(|| {
        let entries = registry();
        let mut by_name = std::collections::HashMap::with_capacity(entries.len() * 3);
        let mut paths = std::collections::HashSet::with_capacity(entries.len());
        let mut resources = std::collections::HashSet::new();
        for e in entries {
            if let Some(p) = e["path"].as_str() {
                paths.insert(p);
                if let Some(res) = p.split('.').next() {
                    resources.insert(res);
                }
                by_name.entry(p.to_owned()).or_insert(e);
                by_name
                    .entry(format!("goat_{}", p.replace('.', "_")))
                    .or_insert(e);
            }
            if let Some(n) = e["name"].as_str() {
                by_name.entry(n.to_owned()).or_insert(e);
            }
            if let Some(aliases) = e["aliases"].as_array() {
                for alias in aliases.iter().filter_map(Value::as_str) {
                    by_name.entry(alias.to_owned()).or_insert(e);
                }
            }
        }
        CatalogIndex {
            by_name,
            paths,
            resources,
        }
    })
}

pub fn entry(name: &str) -> Option<&'static Value> {
    catalog_index().by_name.get(name).copied()
}
/// Whether this host's agent surface lists `path` (registry and catalog; core::instructions).
pub fn listed(path: &str) -> bool {
    catalog_index().paths.contains(path)
}
pub fn version() -> String {
    catalog::fingerprint(catalog::SOURCES)
}
/// Whether `name` is a resource: the part before the first dot of some path.
pub fn is_resource(name: &str) -> bool {
    catalog_index().resources.contains(name)
}
/// goat_describe's refusal of `query` with a `path` that is not a resource (GOAT 1 describe.ts:184).
pub fn not_a_resource(name: &str) -> String {
    format!(
        "With query, path narrows the search to one resource, and {name} is not a resource name. Call goat_describe without arguments for the resource names."
    )
}
/// goat_call's answer for a path no entry has: names it (capped) and points at search (GOAT 1
/// handlers.ts:39-49).
pub fn unknown_path_message(path: &str) -> String {
    let shown: String = path.chars().take(200).collect();
    format!("No GOAT path or tool is named {shown}. Search with goat_describe {{ query }}.")
}
/// The search goat_describe runs for a name that is no path or resource (GOAT 1
/// describe.ts:316-327): full detail becomes summary; limit and cursor carry over.
pub fn unknown_name_search(name: &str, detail: &str, args: &Value) -> Value {
    let detail = if detail == "full" { "summary" } else { detail };
    let mut search = json!({"query": name, "detail": detail});
    for key in ["limit", "cursor"] {
        if let Some(value) = args.get(key) {
            search[key] = value.clone();
        }
    }
    search
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Most bytes of one tool as an engine lists it (name, description, input schema; what the
    /// Full tool listing sends per tool). Codex cuts the middle out of a resident entry over
    /// 4,000 B, and Antigravity's 8 KiB tool-result cap (goat_describe detail:"full") is held by
    /// goat2-host-mcp's describe tests, so every listed tool stays under the tighter one.
    const LISTED_TOOL_MAX_BYTES: usize = 4_000;

    #[test]
    fn indexed_lookup_matches_linear_scan_for_every_entry_and_unknown() {
        let linear = |name: &str| {
            registry().iter().find(|e| {
                e["path"] == name
                    || e["name"] == name
                    || e["path"]
                        .as_str()
                        .is_some_and(|p| format!("goat_{}", p.replace('.', "_")) == name)
                    || e["aliases"]
                        .as_array()
                        .is_some_and(|a| a.iter().any(|v| v == name))
            })
        };
        let mut keys = vec![
            "".into(),
            "unknown.path".into(),
            "goat_no_such_tool".into(),
            "none".into(),
        ];
        for e in registry() {
            if let Some(p) = e["path"].as_str() {
                keys.push(p.to_owned());
                keys.push(format!("goat_{}", p.replace('.', "_")));
                if let Some(res) = p.split('.').next() {
                    assert!(is_resource(res), "resource {res}");
                }
            }
            if let Some(n) = e["name"].as_str() {
                keys.push(n.to_owned());
            }
            if let Some(aliases) = e["aliases"].as_array() {
                keys.extend(aliases.iter().filter_map(Value::as_str).map(str::to_owned));
            }
        }
        assert!(!is_resource("unknown_res") && !is_resource(""));
        for key in &keys {
            let expected = linear(key);
            let actual = entry(key);
            assert_eq!(actual.is_some(), expected.is_some(), "presence for {key}");
            if let (Some(a), Some(b)) = (actual, expected) {
                assert!(std::ptr::eq(a, b), "entry({key}) ptr mismatch");
            }
            assert_eq!(
                listed(key),
                registry().iter().any(|e| e["path"] == *key),
                "listed({key})"
            );
        }
    }

    #[test]
    fn pull_request_create_is_a_keyed_local_thread_write() {
        let tool = entry("pull_request.create").expect("pull_request.create is listed");
        assert_eq!(tool["name"], "goat_pull_request_create");
        assert_eq!(tool["effect"], "write");
        assert_eq!(tool["requires"], "thread");
        assert_eq!(tool["capability"], "pr.open");
        assert_eq!(tool["requiresApproval"], true);
        assert_eq!(tool["idempotency"], "key");
        assert_eq!(tool["keyRequired"], true);
        assert_eq!(tool["reconcile"], "pull_request.list");
        assert_ne!(tool["hostRoutable"], true);
        assert!(tool["guide"].as_str().unwrap().contains("scope search"));
        let schema = &tool["inputSchema"];
        let generated =
            goat2_contracts::codegen::schema_value::<goat2_contracts::PullRequestCreateMcpInput>();
        assert_eq!(schema, &inline_schema_defs(generated));
        assert_eq!(schema["additionalProperties"], false);
        assert_eq!(schema["required"], json!(["title", "clientRequestId"]));
        assert_eq!(schema["properties"]["threadId"]["type"], "string");
        assert_eq!(schema["properties"]["body"]["maxLength"], 65536);
        assert_eq!(schema["properties"]["draft"]["type"], "boolean");
        assert_eq!(schema["properties"]["link"]["type"], "boolean");
        assert!(!schema.to_string().contains("$ref"));
    }

    #[test]
    fn every_listed_tool_fits_the_4_000_byte_ceiling() {
        let over: Vec<(String, usize)> = registry()
            .iter()
            .map(|e| {
                let tool = json!({"name": e["name"], "description": e["description"], "inputSchema": e["inputSchema"]});
                (e["path"].as_str().unwrap_or_default().to_owned(), tool.to_string().len())
            })
            .filter(|(_, bytes)| *bytes > LISTED_TOOL_MAX_BYTES)
            .collect();
        assert!(
            over.is_empty(),
            "listed tools over {LISTED_TOOL_MAX_BYTES} B: {over:?}"
        );
    }

    #[test]
    fn origin_report_catalog_advertises_4000_utf16_summary_limit() {
        let tool = entry("origin.report").expect("origin.report is listed");
        let desc = tool["description"].as_str().expect("description");
        assert!(
            desc.contains("4000") && desc.contains("UTF-16"),
            "origin.report description must advertise the 4000 UTF-16 char limit: {desc}"
        );
        let summary = &tool["inputSchema"]["properties"]["summary"];
        assert_eq!(summary["type"], "string");
        assert_eq!(summary["minLength"], 1);
        assert_eq!(summary["maxLength"], 4000);
        let summary_desc = summary["description"]
            .as_str()
            .expect("summary description");
        assert!(
            summary_desc.contains("4000") && summary_desc.contains("UTF-16"),
            "origin.report summary schema description must advertise 4000 UTF-16 limit: {summary_desc}"
        );
        let guide = tool["guide"].as_str().expect("guide");
        assert!(
            guide.contains("4000") && guide.contains("UTF-16"),
            "origin.report guide must advertise 4000 UTF-16 limit: {guide}"
        );
    }

    /// R1-L2: project.read/create/update output schemas stay typed contracts after the Antigravity
    /// 8 KiB compaction: every `Project` field, its required set, and a type on every field.
    #[test]
    fn project_output_schemas_keep_every_typed_project_field() {
        let generated = goat2_contracts::codegen::schema_value::<goat2_contracts::Project>();
        let keys = |v: &Value| -> std::collections::BTreeSet<String> {
            v["properties"]
                .as_object()
                .expect("properties")
                .keys()
                .cloned()
                .collect()
        };
        let fields = keys(&generated);
        for path in ["project.read", "project.create", "project.update"] {
            let out = &entry(path).expect("project entry")["outputSchema"];
            let mut have = keys(out);
            if path == "project.create" {
                assert!(
                    have.remove("commitError"),
                    "project.create lost commitError"
                );
            }
            assert_eq!(have, fields, "{path} outputSchema fields");
            assert_eq!(out["required"], generated["required"], "{path} required");
            assert_eq!(out["type"], "object", "{path}");
            for (name, schema) in out["properties"].as_object().expect("properties") {
                assert!(
                    ["type", "anyOf", "$ref"]
                        .iter()
                        .any(|key| schema.get(*key).is_some()),
                    "{path}.{name} has no type"
                );
            }
        }
    }

    #[test]
    fn fork_and_merge_back_offer_only_the_source_points_they_serve() {
        for path in ["thread.fork", "thread.merge_back"] {
            let tool = entry(path).expect("in catalog");
            let kinds: Vec<_> = tool["inputSchema"]["properties"]["sourcePoint"]["oneOf"]
                .as_array()
                .expect("source points")
                .iter()
                .map(|point| point["properties"]["type"]["const"].clone())
                .collect();
            assert_eq!(kinds, ["latest_stable", "run"], "{path}");
            let guide = tool["guide"].as_str().expect("guide").to_lowercase();
            assert!(!guide.contains("checkpoint"), "{path}: {guide}");
        }
    }

    #[test]
    fn computer_use_catalog_allows_foreground_and_never_recommends_excluded_apps() {
        let req = entry("computer_use.request").expect("computer_use.request in catalog");
        let guide = req["guide"].as_str().expect("guide string");
        let guide_lower = guide.to_lowercase();
        for stale_false_claim in [
            "not available yet",
            "returns unavailable",
            "foreground:true) is not available",
            "foreground: true) is not available",
        ] {
            assert!(
                !guide_lower.contains(stale_false_claim),
                "DF-601 regression: computer_use.json guide must not claim `{stale_false_claim}`:\n{guide}"
            );
        }
        assert!(
            guide.contains("foreground: true"),
            "computer_use.json guide must document foreground: true approval:\n{guide}"
        );
        assert!(
            guide.contains("needs_human"),
            "computer_use.json guide must document needs_human approval flow:\n{guide}"
        );

        let examples = req["examples"].as_array().expect("examples array");
        assert!(
            examples
                .iter()
                .any(|ex| ex["args"]["foreground"] == json!(true)),
            "computer_use.json should include a foreground: true example"
        );
        for ex in examples {
            if let Some(apps) = ex["args"]["apps"].as_array() {
                for app in apps {
                    let app_str = app.as_str().unwrap_or("").to_lowercase();
                    for excluded in [
                        "system settings",
                        "com.apple.systempreferences",
                        "1password",
                        "bitwarden",
                        "keepass",
                        "keychain",
                        "si.goat.goat2",
                    ] {
                        assert!(
                            !app_str.contains(excluded),
                            "computer_use.json example must not target excluded app `{excluded}`: {ex}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn screen_target_api_catalog_documents_refused_result_and_desktop_methods() {
        // The phone verbs the cell exposes are listed in the full API, the compact core and the
        // phone topic alike, the waitAuth human handoff included.
        for verb in [
            "pressKey(",
            "waitFor(",
            "waitGone(",
            "waitStable(",
            "waitAuth(",
            "releaseHid(",
        ] {
            for (name, text) in [
                ("SCREEN_TARGET_API", SCREEN_TARGET_API),
                ("SCREEN_TARGET_API_CORE", SCREEN_TARGET_API_CORE),
                ("SCREEN_TARGET_API_PHONE", SCREEN_TARGET_API_PHONE),
            ] {
                assert!(text.contains(verb), "{name} must document phone {verb}");
            }
        }
        assert!(
            SCREEN_TARGET_API_CORE.len() <= 2_400,
            "SCREEN_TARGET_API_CORE must stay compact (<= 2,400 B), got {} B",
            SCREEN_TARGET_API_CORE.len()
        );
        for (name, slice) in [
            ("SCREEN_TARGET_API", SCREEN_TARGET_API),
            ("SCREEN_TARGET_API_CORE", SCREEN_TARGET_API_CORE),
            ("SCREEN_TARGET_API_ERRORS", SCREEN_TARGET_API_ERRORS),
        ] {
            assert!(
                slice.contains("RefusedResult"),
                "{name} must document RefusedResult"
            );
            assert!(
                slice.contains("throwOnRefusal"),
                "{name} must document throwOnRefusal opt-in"
            );
        }
        for (name, slice) in [
            ("SCREEN_TARGET_API", SCREEN_TARGET_API),
            ("SCREEN_TARGET_API_CORE", SCREEN_TARGET_API_CORE),
        ] {
            for method in [
                "bringToFront(",
                "endForeground(",
                "menuBarExtras(",
                "listTabs(",
                "keep(",
                "select(",
                "values:",
            ] {
                assert!(
                    slice.contains(method),
                    "{name} missing live method/property `{method}`"
                );
            }
        }
        assert!(SCREEN_TARGET_API_APP.contains("bringToFront()"));
        assert!(SCREEN_TARGET_API_APP.contains("endForeground()"));
        assert!(SCREEN_TARGET_API_APP.contains("menuBarExtras"));
        for text in [SCREEN_TARGET_API, SCREEN_TARGET_API_APP] {
            for required in [
                "waitForSettle",
                "quietMs",
                "noisyCeilingMs",
                "noisy_ceiling",
            ] {
                assert!(text.contains(required), "app contract misses {required}");
            }
        }
        assert!(SCREEN_TARGET_API_APP.contains("stale_basis"));
        assert!(SCREEN_TARGET_API_APP.contains("background_unavailable"));
    }

    #[test]
    fn catalog_has_zero_goat_preview_leaks_and_matches_runtime_contracts() {
        // P0 #1: zero stale GOAT 1 `goat_preview_*` references anywhere in registry or screen API.
        for e in registry() {
            let serialized = serde_json::to_string(e).expect("serialize catalog entry");
            assert!(
                !serialized.contains("goat_preview_"),
                "catalog entry `{}` still references deleted GOAT 1 tool `goat_preview_*`",
                e["path"]
            );
        }
        for (name, slice) in [
            ("SCREEN_TARGET_API", SCREEN_TARGET_API),
            ("SCREEN_TARGET_API_CORE", SCREEN_TARGET_API_CORE),
            ("SCREEN_TARGET_API_TAB", SCREEN_TARGET_API_TAB),
            ("SCREEN_TARGET_API_APP", SCREEN_TARGET_API_APP),
            ("SCREEN_TARGET_API_PHONE", SCREEN_TARGET_API_PHONE),
            ("SCREEN_TARGET_API_ERRORS", SCREEN_TARGET_API_ERRORS),
        ] {
            assert!(
                !slice.contains("goat_preview_"),
                "{name} must never reference deleted `goat_preview_*`"
            );
        }

        // handoff.create references live goat_screen_run fill methods and alone-in-turn rule.
        let handoff = entry("handoff.create").expect("handoff.create in catalog");
        let handoff_guide = handoff["guide"].as_str().expect("handoff guide");
        for required in [
            "alone in its turn",
            "tab.fillSecret(target, secretRef)",
            "tab.fillLogin(secretRef, target?)",
            "tab.fillOneTimeCode(secretRef, target?)",
            "tab.fillCard(secretRef, target?)",
            "app.fillSecret(target, secretRef)",
            "app.fillLogin(secretRef, usernameTarget?, passwordTarget?)",
            "phone.fillSecret(handle, mode?, target?)",
        ] {
            assert!(
                handoff_guide.contains(required),
                "handoff.create guide missing `{required}`"
            );
        }

        // P0 #2: screen.phone() + topic="phone" + arg-order trap + device.json cross-links.
        assert!(SCREEN_TARGET_API_TOPICS.contains(&"phone"));
        let phone_doc = screen_target_api_topic("phone").expect("phone topic");
        assert!(
            SCREEN_TARGET_API_CORE.contains("screen.phone")
                || SCREEN_TARGET_API_CORE.contains("phone(q?:any):Promise<Phone>")
        );
        for required in [
            "screen.phone(",
            "phone.claimControl()",
            "phone.type(target, text)",
            "TARGET FIRST",
            "phone.fillSecret(",
            "taint_abort",
            "privacy_curtain_active",
            "stale_control_epoch",
            "control_locked",
            "control_paused",
            "emergency_stopped",
            "tainted_session",
            "stale_reference",
            "wait_auth_pending",
            "incoming_call_active",
            "no_secure_target_detected",
            "device_not_found",
            "invalid_argument",
            "policy_denied",
        ] {
            assert!(
                phone_doc.contains(required),
                "SCREEN_TARGET_API_PHONE missing `{required}`"
            );
        }
        for path in ["device.list", "device.open", "device.screenshot"] {
            let guide = entry(path).expect(path)["guide"].as_str().expect("guide");
            assert!(
                guide.contains("screen.phone("),
                "{path} guide should cross-link screen.phone()"
            );
        }

        // P0 #3: RefusedResult exact fields matching prelude.js.
        for (name, slice) in [
            ("SCREEN_TARGET_API", SCREEN_TARGET_API),
            ("SCREEN_TARGET_API_CORE", SCREEN_TARGET_API_CORE),
            ("SCREEN_TARGET_API_ERRORS", SCREEN_TARGET_API_ERRORS),
        ] {
            for field in [
                "recoverable",
                "effectStarted",
                "nothingSent",
                "code",
                "refusalCode",
                "recoveryAction",
                "reason",
                "nextStep",
                "nextCall",
                "playbook",
                "retryAfterMs",
                "warnings",
                "result",
            ] {
                assert!(
                    slice.contains(field),
                    "{name} RefusedResult missing exact prelude.js field `{field}`"
                );
            }
        }

        // P0 #5: tab.waitFor({ download: true }) must NOT be advertised as working.
        for (name, slice) in [
            ("SCREEN_TARGET_API", SCREEN_TARGET_API),
            ("SCREEN_TARGET_API_TAB", SCREEN_TARGET_API_TAB),
        ] {
            assert!(
                !slice.contains("{ download: true }"),
                "{name} must not advertise unsupported tab.waitFor({{ download: true }})"
            );
            assert!(
                !slice.contains("download?: object"),
                "{name} must not advertise unsupported download return field"
            );
            assert!(
                slice.contains("refuse"),
                "{name} should note that tabs refuse waitFor({{ download }})"
            );
        }
    }
}

/// `listed_contract_schema` is exact only for schemas whose `$ref`s carry no sibling assertion and
/// whose `format`s sit on integers with explicit bounds. A future contract change outside that
/// shape (e.g. a sibling `maximum` beside a `$ref`, which draft 2020-12 applies together with the
/// definition's) must change the compaction first; this test stops it.
#[cfg(test)]
mod listed_contract_schema_shape_tests;
