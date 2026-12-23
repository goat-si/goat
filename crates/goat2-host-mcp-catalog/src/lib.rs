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
pub const SCREEN_TARGET_API: &str = r#"// goat_screen_run cell API, contract screen-target/36. Await every call, alone or in one Promise.all; the cell's return value comes back as JSON.
// At most 4 calls wait for answers at once (pendingCalls); a fifth throws pending_limit with nothing sent: await some first.
// Every target goes: observe, confirm it is the right one, act, observe the effect, check the task, then hand back or finish.
// Stop from the person ends the cell at once.
type ElementHandle = { readonly elementHandle: string }; // a copy is refused
type Target = ElementHandle | number | string | { window: [x: number, y: number] } | [x: number, y: number] | { role?: string; name: string } | { id: string };
// number: [N] in the latest observe. string: a tab's Playwright selector or snapshot ref, or an app element's name (reads once if needed).
// { id }: an app element's accessibility id, as its observation lists it; language-independent.
// { window: [x, y] }: macOS app window points from the window's top-left (the unit of app element frames), recommended first; [x, y]: pixels of the latest screenshot.
// macOS app points stay usable after input until the window moves or resizes (observe first after input that changed content); tab [x, y] survive clicks and end on other input, the next observe() or screenshot(), or a new page.
// Linux and Windows apps take points only in click: [x, y] pixels of a screenshot whose window position the driver proved (else unsupported, nothing sent), usable after input until the window moves, resizes or rescales (stale_reference: take a new screenshot); other app actions there use observe() numbers.
type Done = { ok: true; verdict: "confirmed" | "unverifiable" | "suspected_noop"; note?: string; warnings?: string[]; settle?: Settle; result?: { debug: { value?: unknown; evidence: string[] } } };
type SettleWait = true | { quietMs?: number; noisyCeilingMs?: number; timeoutMs?: number }; // apps only: return once the window was quiet for quietMs (80), or still changes noisyCeilingMs (600) after its first change; at most timeoutMs (1000, max 5000)
type Settle = { settled: boolean; outcome: string; reason: string; quietMs: number; watched: "events" | "window_list"; pageLoading?: true; nativeReason?: string }; // reason: "quiet_window", "noisy_ceiling" or why not; no proof of the effect. window_list misses changes inside the window
type RefusedResult = { ok: false; verdict: "refused"; recoverable: true; effectStarted: boolean; nothingSent: boolean; code: string; refusalCode: string; recoveryAction: "retry" | "use_different_tool"; reason: string; nextStep: string; nextCall?: string; playbook?: string; retryAfterMs?: number; warnings?: string[]; result?: { debug: { value?: unknown; evidence: string[] } } };
// suspected_noop: sent, but its effect was not seen; later inputs still run; observe when the next step depends on it.
// warnings: driver notes that may change what you believe (focus restoration, disabled actions).
// screen.debug = true adds diagnostic details to every input in this cell; verify: true on a supported app input reads evidence and adds details for that call.
// RefusedResult (2-tier refusal pass-through): Tier 2 operational and unknown/unmapped driver refusals (driver_refused, not_editable, window_not_key, input_busy, control_unsupported, or unfamiliar codes) return RefusedResult non-throwing by default so the cell can adapt or try fallbacks without aborting (pass { throwOnRefusal: true } to opt in to throwing ScreenError). Tier 1 hard-blocks (permission_denied, stopped_by_person, user_intervened, screen_locked, private, app_excluded, policy/confirmation guards) and malformed calls throw ScreenError.
type ReadTime = { ms?: number; phases?: { driverMs: number; parseMs: number; renderMs: number; bridgeMs: number } };
// Observation targetRef, targetGeneration, surfaceGeneration and phases are readable but non-enumerable (lost in spread, JSON and screen.values copies); screen.debug = true makes them enumerable and adds phases.hops to app reads when proxy timing is available.
// ReadTime (observe, screenshot): host time of the read (driver call or a tab's browser snapshot; tree parsing; rendering; the rest); absent if it would not fit the reply.
type Shot = { imageRef: string; pixelWidth: number; pixelHeight: number; sourceWidth?: number; sourceHeight?: number; scale?: number; crop?: Rect; hash?: string; unchanged?: string | true; unchangedFromImageRef?: string; omitted?: boolean; [k: string]: unknown };
type Rect = { x: number; y: number; width: number; height: number }; type ShotOptions = { scale?: number; crop?: Rect; detail?: "auto" | "high"; format?: "png" | "jpeg"; quality?: number; dedupe?: boolean; skipUnchanged?: boolean };
// The picture returns as an image beside the cell's JSON under its imageRef; [x, y] count its pixels from the top-left. omitted: over the cell's image limit.
// ShotOptions: scale 0.1-2 (delivered pixels per CSS pixel or window point); crop in CSS viewport pixels or window points; long edge 1280, or 2048 with detail "high"; dedupe: a picture you already have comes back as unchanged, without bytes; skipUnchanged (apps only): a window that still looks like its last picture you have answers { unchanged: true, unchangedFromImageRef } without a new picture.
// [x, y] is a pixel of the latest picture as delivered, scaled or cropped too: never convert it. sourceWidth/sourceHeight: the captured pixels it shows.
// A key (option, query or tab condition) a method below does not take is refused unsent (invalid_argument), naming those it takes.
// Diagnostic value: observed evidence and window reports when available.
// confirmed: the effect is proven. unverifiable: sent, its effect unproven and maybe already done — NEVER confirmation that text/action landed,
// so verify with observe()/waitFor()/readback before claiming success, and never resend blindly. Tier 2 / unknown driver refusals return RefusedResult unless { throwOnRefusal: true } is passed; Tier 1 hard-blocks and malformed calls throw
// ScreenError { code, message, nothingSent, effectStarted?, nextStep?, safety?, refused?, detail? };
// after nothingSent the cell goes on as before. GOAT refuses on its own only with strict input guards on (Settings > Computer use):
// a failed write that may have landed stops later input, and chat sends without { send: true },
// chat point clicks, paste and table name cells are refused unsent.
// nothingSent covers only its own call: a cell ending on it after an earlier input went out keeps
// that input's safety, and its nextStep names that input; read again before resending it.
// Pass { send: true } only on the final action that submits or sends a message, after the person confirmed;
// keep it off while typing a draft or pressing Enter to search. Never paste from the system clipboard (cmd+v on macOS / ctrl+v on Windows & Linux) unless this cell copied the clipboard content itself.
// Diff text uses + added, ~ changed and - removed rows; unchanged rows keep their numbers. Tab focus changes use focus [N] or focus none.
// obs.ref(n) holds an element across awaits, passed as the target argument itself; refused unsent (stale_reference) after the target is read again (observe({after}) pages keep it). Bare numbers always mean the latest observation. Arguments are plain data.
interface Observation extends ReadTime { ref(n: number): ElementHandle; effect?: string; // first post-input diff: window evidence, not proof of the intended effect
  text: string; observationId: string; snapshot?: string; mode: "full" | "diff" | "query"; baseObservationId?: string;
  targetRef: { id: string; kind: "app" | "tab"; generation: number };
  targetGeneration: number; surfaceGeneration: number; // control and document generations; a change retires refs
  scope: string; complete: boolean; truncated: boolean; loading: boolean;
  omitted?: { kind: "frames" | "virtualized" | "pixels" | "budget"; detail?: string }[]; // absence there proves nothing
  resetReason?: string; // an unsafe diff, including tab frame refs, came back full, never as "no change"
  incompleteSearch?: boolean; // a query that could not search everything: a miss proves nothing
  rolesPresent?: string[]; // app role-query miss: up to 32 sorted bare roles from this read (filtered if the driver filtered)
  warnings?: string[]; // apps, as on Done
  otherWindows?: { window_id: number; title: string }[]; // apps: the app's other windows on screen, as this cell listed them
  title?: string; url?: string; image?: Shot } // image: with screenshot: true
interface TargetBase { kind: "app" | "tab"; identity: string; environment: string; generation: number;
  owner?: string; // tabs: agent, unclaimed or human; profile and privacy too when the host knows them
  capabilities: string[]; note?: string; // note: GOAT's own notes for this app or site
  observe(o?: { diff?: boolean; screenshot?: boolean | ShotOptions; interactiveOnly?: boolean; fullPage?: boolean; scope?: string; selector?: string; baseObservationId?: string }): Promise<Observation>; // defaults to diff: true after the first observe; pass { diff: false } for a fresh full snapshot; fullPage/scope/selector/baseObservationId are tabs only; app numbers from the latest full read stay valid until rows are added, removed or renumbered, then apply diffs and use the latest observation, or diff: false for the whole tree
  screenshot(o?: ShotOptions): Promise<ReadTime & Shot>; // tabs: element numbers then need a new observe()
  click(t: Target, o?: { button?: "right"; count?: number; send?: boolean; timeoutMs?: number; checked?: boolean; action?: "press" | "show_menu" | "pick" | "confirm" | "cancel" | "open" | "show_alternate_ui" | "show_default_ui" | string; modifiers?: ("cmd" | "shift" | "alt" | "ctrl")[]; verify?: boolean; throwOnRefusal?: boolean; waitForSettle?: SettleWait }): Promise<Done | RefusedResult>; // tabs: count 1, 2 or 3; tabs only: timeoutMs waits for the target (5 s), checked sets a checkbox, radio or switch, clicking only when it differs; apps only: action. Never pass foreground/delivery_mode to click (use app.bringToFront()). Tab verify adds diagnostics without extra reads. App verify: true reads the window list before and after the input, beside a read of the acted element when a unique label with text or selection names it; with no new window it relists up to 3 more times, 100 ms apart (4 for one that opens or closes a window). Element changes are evidence only; a window proven opened or closed confirms. A suspected_noop right after a whole observe gets one more window read whose changed rows confirm it (never a close); that read replaces earlier numbers
  type(text: string, t?: Target, o?: { send?: boolean; replace?: boolean; verify?: boolean; throwOnRefusal?: boolean; waitForSettle?: SettleWait }): Promise<Done | RefusedResult>; // text FIRST, target SECOND (opposite of phone.type(target, text)); verify: as on click; apps only: replace
  press(key: string, t?: Target, o?: { send?: boolean; verify?: boolean; holdMs?: number; delivery_mode?: "foreground" | "background"; deliveryMode?: "foreground" | "background"; throwOnRefusal?: boolean; waitForSettle?: SettleWait }): Promise<Done | RefusedResult>; // "Enter", "cmd+a" (macOS) / "ctrl+a" (Win/Linux); apps focus the target, tabs click it first; apps only: holdMs 0..30000 (driver support), delivery_mode/deliveryMode: "foreground" ONLY on app.press() (never with send: true; other actions use app.bringToFront())
  scroll(t: Target | null, direction: "up" | "down" | "left" | "right", amount?: number): Promise<Done | RefusedResult>;
  setValue(t: Target, value: string, o?: { throwOnRefusal?: boolean; waitForSettle?: SettleWait }): Promise<Done | RefusedResult>;
  drag(from: Target | { x: number; y: number }, to: Target | { x: number; y: number }, o?: { send?: boolean; verify?: boolean; steps?: number; throwOnRefusal?: boolean; waitForSettle?: SettleWait }): Promise<Done | RefusedResult>;
  waitFor(c: Condition, o?: number | { timeoutMs?: number }): Promise<{ met: boolean }>; // tabs 15 s default, apps 10 s max; answers within the cell; tabs: waitFor({ download: true | { filename?, url? } }) answers a download the tab started after your latest action (30 s default, 120 s max) with { download: { filename, path, bytes, mimeType, state } }
  verify(c: Condition): Promise<{ met: boolean }> }
// Tab Condition: { text } | { url } | { load: "load" | "domContentLoaded" | "networkIdle" } | { target } | { role, name? },
// and with target or role: enabled?, value?, checked?, selected? (true/false or exact value of the one match) and state?: "attached" | "detached" | "visible" | "hidden".
// networkIdle: loaded, and no main-frame or same-origin request open for 0.5 s. url: a substring, or with * a glob of the whole URL (* spans anything, / included). { download } alone waits for a download (verify checks for one now).
// text is visible page text, not the title. After goto, back, forward or reload the same tab acts on the new page.
// Never click a file input: upload() it. Custom dropdown: click, observe(), click the option.
// Read typed CJK or autocomplete text back before Enter.
// A canvas, map or drawing has no elements inside: click [x, y] from tab.screenshot(); other input retires those points (stale_reference: take a new one). scroll may leave the page moving.
// A selector still matching nothing 2 s after its page loaded throws target_missing, nothing sent; waitFor({ target }) waits for one that appears later.
interface Tab extends TargetBase { status(): Promise<object>; claim(): Promise<object>; keep(reason?: string): Promise<object>; // tabs you opened need no claim; keep("deliverable") retains an agent-opened tab
  hover(t: Target, o?: { timeoutMs?: number }): Promise<Done>; // moves the pointer over it, showing hover-only controls; a selector matching several hovers the first
  goto(url: string): Promise<Done>; back(): Promise<Done>; forward(): Promise<Done>; reload(): Promise<Done>; close(): Promise<Done>; // close: a tab this agent opened
  select(t: Target, v: string | string[] | { value?: string; label?: string; values?: string[] }): Promise<Done>; // native <select> option selection
  read(): Promise<object>; fetch(url: string, o?: { format?: "markdown" | "text" }): Promise<object>; // fetch runs in the page, so its CORS and CSP apply; a failure's detail is cors, csp, dns or network
  fillLogin(secretRef: string, t?: Target): Promise<object>; fillCard(secretRef: string, t?: Target): Promise<object>;
  fillOneTimeCode(secretRef: string, t?: Target): Promise<object>;
  fillSecret(t: Target | { selector: string }, secretRef: string): Promise<object>; // observed elements and exact observed names are focused first; any other string is a CSS selector
  upload(t: Target, files: string[]): Promise<object>;
  dialog(action: "accept" | "dismiss", promptText?: string): Promise<object>;
  evaluate(expression: string): Promise<unknown>;
  logs(o?: { since?: string }): Promise<object>; // since is an inclusive ISO 8601 instant
  emulate(o: { viewport?: { width: number; height: number; deviceScaleFactor?: number; isMobile?: boolean; hasTouch?: boolean }; colorScheme?: "light" | "dark" | "no-preference"; reducedMotion?: "reduce" | "no-preference"; offline?: boolean; latencyMs?: number; reset?: true }): Promise<object>; // lasts until the cell ends
  network(o?: { url?: string; method?: string; status?: number; resourceType?: string; failedOnly?: boolean; limit?: number }): Promise<object>; // recorded HTTP requests, redacted
  wsFrames(o?: { url?: string; direction?: "sent" | "received"; limit?: number }): Promise<object>; // recorded WebSocket frames, redacted previews
  analyze(): Promise<object>; // one call: page, timing, endpoints, failures, DOM counts, storage key names, emulation
  getByText(s: string, o?: { exact?: boolean }): Locator; getByLabel(s: string, o?: { exact?: boolean }): Locator; getByPlaceholder(s: string, o?: { exact?: boolean }): Locator; getByTestId(id: string): Locator; // like getByRole/locator: chainable, then click/type/fill/press/hover/select/text/count; getByText picks the innermost element with the text
  waitForFunction(expression: string, o?: number | { timeoutMs?: number; pollingMs?: number }): Promise<{ met: boolean; value?: unknown }>; // polled until truthy (15 s default, 30 s max); read-only: the browser refuses any side effect (evaluation_failed) and cookies are refused; the value is masked
  annotatedScreenshot(): Promise<Shot & { marks: { n: number; box: object }[] }>; // a fresh observation whose image has numbered boxes: mark n is element [n] (tab.click(n))
  pdf(o?: { landscape?: boolean; printBackground?: boolean; scale?: number; paper?: "letter" | "legal" | "a4" | "a3" | "tabloid"; pageRanges?: string }): Promise<{ path: string; bytes: number; pages?: number }>; // up to 4 MiB, saved on the host (owner-only, newest 16 per thread); refused (redaction_refused) when any DOM string or the printed text holds a secret, or the page embeds a frame from another site
  exportHar(o?: { url?: string; limit?: number }): Promise<{ har: object; truncated: boolean }>; // HAR 1.2 from the redacted network record: no query values, cookies or bodies; other headers "[redacted]"
  route(pattern: string, spec: "abort" | "continue" | { abort: true | string } | { fulfill: { status?: number; headers?: object; body?: string; json?: unknown; contentType?: string } } | { continue: { headers?: object; removeHeaders?: string[] } } | { delay: number }, o?: { times?: number }): Promise<object>; // intercepts the tab's requests until the cell ends (the newest route wins); never sign-in or payment hosts (or their parent domains), cookie, credential, Origin, Referer or Sec-* headers (set or removed), or url rewrites
  unroute(pattern?: string): Promise<object> } // removes one route, or every route; held requests go on
// App Condition: { role?, name?, value?, enabled?, selected? } | { window: "exists" | "gone" | "hidden" }. "gone" is met, and bound "closed", only when the driver proves the window closed.
// waitFor({gone: true, role?, name?}) is met only when a complete check of the window finds no match; name matches labels and values too. Otherwise { met: false, reason: "still_present" | "incomplete_read" }; on Windows the check is never complete.
// Narrow waitFor/verify with { role: "AXStaticText", value: "702" } or { value: "702" } when several elements share a role, or { name, value } when named.
// Decided steps in one app window: start them together and await once to send one GOAT-side group,
// each member an individual driver call, in order: await Promise.all(["7", "+", "2", "="].map((k) => app.click(k)));
// An await on each call, as in a for loop, sends each alone. Each gets its own result;
// with strict input guards on, later group members are not run after a failed step, so read every result: only a step whose own result says nothingSent went unsent.
// Bind a window an input opened (a chat, a document) from otherWindows to read it: screen.app({ bundle_id, window_id }).
// A large window keeps its toolbar and visible items first; omitted names what was left out and the next part,
// which app.observe({ after: n }) reads from the same read. app.observe({ query: { role?, name?, text?, id? } })
// searches up to 4,096 elements for matches on every field, with their ancestors as context.
// app.observe({ mode: "diff", deltaOnly: true }) returns only { unchanged, added, changed, removed, basis, axRevision?, treeAgeMs? }. After input it reads the window; repeated without input, basis "notifications" means the app reported no change since a tree read treeAgeMs ago (1 s at most), no proof that an action worked.
// app.observe({ depth: 1..10 }) reads the window and shows it to that depth; "(+K)" counts children left out. app.observe({ within: n }) then shows [n]'s subtree from that same read, sending nothing, and keeps its numbers; a newer read or any input ends it.
interface App extends TargetBase { menu(path: string[], o?: { send?: boolean; verify?: boolean; throwOnRefusal?: boolean; waitForSettle?: SettleWait }): Promise<Done | RefusedResult>; launch(): Promise<Done>; // macOS: menu() normally runs the item in the background while the menus stay closed; menu_item_disabled = the item is off now, so observe and do not take the foreground for it. Windows non-HMENU apps (WinUI 3/WPF/Ribbon/Chromium) may refuse menu() with background_unavailable: use observe() UIA controls, shortcuts, or bringToFront()
  bringToFront(): Promise<Done | RefusedResult>; endForeground(): Promise<Done | RefusedResult>; // foreground handoff when background input does not land or returns background_unavailable; while held, plain inputs that work in background stay background and pre-dispatch background_unavailable inputs auto-escalate once per call to foreground until endForeground() (never with send: true); yield on user_interacting/foreground_user_active
  selectText(t: Target, text: string, o?: { occurrence?: number; prefix?: string; suffix?: string; selection?: "text" | "cursor_before" | "cursor_after" }): Promise<Done | RefusedResult>;
  selectOption(t: Target, title: string, o?: { match?: "exact" | "prefix"; throwOnRefusal?: boolean }): Promise<Done | RefusedResult>; // macOS pop-up button, menu button or combo box, by its option title
  hover(t: Target, o?: { throwOnRefusal?: boolean }): Promise<(Done & { hovered: true | "unknown"; hoverRoute?: string; helpText?: string }) | RefusedResult>; // helpText: the element's AXHelp (app text)
  fillSecret(t: Target, secretRef: string): Promise<object>; fillLogin(secretRef: string, usernameTarget?: Target, passwordTarget?: Target): Promise<object>; // observed elements only, never points; never echoed
  // hover never moves your pointer: it answers hovered only when the app saw it (macOS AX/Electron/Chromium, Linux Hyprland), else
  // RefusedResult hover_not_delivered (only GOAT's cursor moved; Windows always): act on the control's element ref instead.
  // selectText (macOS): selects text in a field named by number, id or role and name (never a point) without changing its value; the text must match once
  // unless a zero-based occurrence picks one (prefix and suffix narrow matches); cursor_before or cursor_after places the caret instead.
  windowId?: number; launched: boolean } // launched: screen.app started or reopened it
declare const screen: {
  // Native apps and browser dialogs only; web pages in any browser go through tab()/openTab(), never app().
  // app() without window_id: a running app with one window on screen binds it, never opening another; several
  // windows or processes are ambiguous; for a minimized or hidden window, pass the window_id screen.discover() lists with its title instead of opening a new one.
  // A closed app is launched in the background and its first window bound in the same call; a running
  // one is never relaunched, so with no window yet it throws: call app() again once one shows. The window is sought
  // for 5 s (a last check may take 2 s more); no window then throws, the app still running. Several
  // installed copies: a running one wins, else /Applications. A name shared by apps with different ids is ambiguous.
  // path: a launch_path list_apps lists (macOS) picks the copy to launch.
  // A string is the app's name, or its bundle id when no app has that name. bundleId and windowId are aliases.
  app(q: string | { bundle_id?: string; bundleId?: string; name?: string; path?: string; window_id?: number; windowId?: number }): Promise<App>;
  phone(q?: string | { deviceId?: string; device_id?: string; target?: string; host?: string }): Promise<Phone>; // physical iPhone (USB/Wi-Fi), iOS Simulator, Android/foldable; read-only until claimControl() (0 args)
  launch(q: { bundle_id?: string; bundleId?: string; name?: string; path?: string }): Promise<{ pid: number; windows: object[] }>; // starts it, binds nothing
  menuBarExtras(o?: { pid?: number; owner_pid?: number }): Promise<object>; // lists menu bar extras (macOS, read-only)
  tab(q: string | { tabId?: string; url?: string; mentionId?: string; identity?: string } | object): Promise<Tab>; // accepts a listTabs() summary entry directly; reuse a matching open tab
  openTab(q: { url: string; profileId?: string; incognito?: true }): Promise<Tab>; // profileId: a browser profile the person set up; incognito: the in-memory profile (the tab opens only if the profile is confirmed); http(s) only; serve local files over http://127.0.0.1; an address that does not connect throws and closes its tab, or names it if it could not
  listTabs(): Promise<object[]>; // lists live browser tabs without listing desktop apps
  contactSheet(shots: Shot[] | { shot: Shot; label?: string }[] | Record<string, Shot>, o?: { columns?: number; cellWidth?: number; maxWidth?: number }): Promise<Shot>; // up to 16 screenshots of this cell as one labeled picture (width 1280, at most 2048); return it alone to compare states or widths. Its pixels cannot be clicked
  discover(): Promise<{ apps: unknown; windows: unknown; tabs: unknown; unavailable: object }>; // app and window rows another thread now uses carry inUse: true and holderThreadId (it may have just finished); holdersUnknown: true: some rows were not checked
  state: object; // state values survive later turns until reset; targets survive cells of one turn, but targets must be bound again each turn; rebinding the same unmoved window returns the same target within a turn. A refused stale target names why and the call to bind it again.
  values: Record<string, unknown>; // bounded frozen JSON snapshots (<= 64 KiB/key) persisted across cells/turns until reset
  debug: boolean; // initially false
  cursor: { state(): Promise<object>; setEnabled(enabled: boolean): Promise<object> };
};
type PhoneTarget = ElementHandle | string | { ref: string; snapshotId?: string }; // @eN string, { ref, snapshotId? }, or obs.ref(n) handle
interface Phone { kind: "phone"; identity: string; deviceId?: string; environment: string; generation: number; controlEpoch?: number; capabilities: string[];
  describe(): Promise<object>; // geometry, orientation, lock and control state
  observe(o?: { includeMedia?: boolean; screenshot?: boolean; annotate?: boolean; ifChangedSince?: string; maxElements?: number; skipUnchanged?: boolean }): Promise<object & { unchanged?: boolean; unchangedFromImageRef?: string; snapshotId?: string; ref(idOrIndex: number | string): ElementHandle }>; // annotate: numbered marks on the screenshot (annotated: false when the phone's driver drew none); ifChangedSince: an earlier snapshotId; unchanged: true without elements means that observation and its refs still stand
  tap(t: PhoneTarget | { x: number; y: number }, o?: { coordSpace?: "logical" | "screenshot"; holdMs?: number }): Promise<object>; // both options are for { x, y }; holdMs (1..10000, press and hold) is refused on a ref
  type(t: PhoneTarget, text: string): Promise<object>; // TARGET FIRST, TEXT SECOND (opposite of tab.type/app.type!)
  swipe(from: { x: number; y: number }, to: { x: number; y: number }, o?: { durationMs?: number; motion?: "flick" | "place"; edge?: "none" | "top" | "bottom" | "left" | "right"; coordSpace?: "logical" | "screenshot" }): Promise<object>; // durationMs is clamped to 60..5000
  scrollUntilVisible(o: { targetText?: string; targetRole?: string; targetRefId?: string; direction?: "down" | "up" | "left" | "right"; maxSwipes?: number; stepRatio?: number; movement?: "exact" | "flick"; centerTarget?: boolean; spinnerGraceMs?: number; minVisibleRatio?: number; expectedForegroundBundle?: string }): Promise<{ found: boolean; reason?: string; matchedRef?: string; snapshotId?: string; swipesPerformed?: number }>; // a miss is found: false with a reason
  pinch(center: { x: number; y: number }, scale: number, o?: { spanPt?: number; durationMs?: number; coordSpace?: "logical" | "screenshot" }): Promise<object>; // scale > 1 zooms in
  rotate(center: { x: number; y: number }, angleRadians: number, o?: { radiusPt?: number; durationMs?: number; coordSpace?: "logical" | "screenshot" }): Promise<object>;
  press(button: string): Promise<object>;
  pressKey(key: string): Promise<object>; // keyboard key ("enter", "delete", "tab"); press() is for hardware buttons
  listApps(o?: { query?: string; filter?: "user" | "system" | "all" }): Promise<{ apps: { bundleId: string; name: string }[]; total: number; truncated: boolean }>; // query: a name in Korean or English, or part of an ID
  openApp(app: string): Promise<object>; // bundle/package ID or display name ("설정"); a name several apps share is refused ambiguous_app with candidates
  openUrl(url: string, o?: { targetBundleId?: string }): Promise<object>; // http(s) links; other schemes only when the host allows them
  clipboard(o: { action: "read" | "write"; text?: string; scope?: "none" | "read_only" | "write_only" | "read_write" }): Promise<object>; // refused by default (clipboard_scope_denied); type with type()
  assert(c: { text?: string; gone?: string; label?: string; role?: string; value?: string; enabled?: boolean; foregroundBundle?: string }): Promise<object>; // one screen read, all conditions must hold, else assertion_failed with detail; keeps your refs; never answers about a password screen
  batch(steps: { method: string; target?: PhoneTarget | { x: number; y: number }; args?: object }[], o?: { expectedForegroundBundle?: string; finalObserve?: boolean | { includeMedia?: boolean; screenshot?: boolean; annotate?: boolean; ifChangedSince?: string; maxElements?: number } }): Promise<object>; // 1..16 decided steps, stops at the first failure; finalObserve adds finalObservation
  fillSecret(handle: string, mode?: "keypad" | "ax_press" | "text", target?: PhoneTarget): Promise<object>; // target: the secure field or keypad (a text fill on an unlocked screen needs it); no mode: text with a target or on Android, else keypad
  claimControl(): Promise<object>; // 0 arguments (no guest preempt/owner); required before mutations; the lease outlives the cell
  releaseControl(): Promise<object>; // 0 arguments; works in a halted cell too
  waitFor(text: string, o?: { timeoutMs?: number }): Promise<object>; // polls observe until text shows; returns { refId?, snapshotId }; sends nothing
  waitGone(text: string, o?: { timeoutMs?: number }): Promise<object>; // until text is gone from a complete, unlocked, uncurtained screen
  waitStable(o?: { stableMs?: number; timeoutMs?: number }): Promise<object>; // until the screen stops changing
  waitAuth(reason: string, o?: { timeoutMs?: number }): Promise<object>; // hands a locked phone to the person; resolves once GOAT sees it unlocked
  releaseHid(): Promise<object>; // 0 arguments; drops the device's input session (allowed after a halt)
  emergencyStop(o?: { all?: boolean }): Promise<object>; // stops this phone; { all: true } stops every phone of this machine
}
// Batch decided steps in one cell and observe once at the end. A failed cell still returns its
// receipts; an uncaught host failure is reported as that call's receipt, and a cell that fails in its own
// code also returns value.partial: each call's return before the failure. Every cell outcome, result or error, carries windowsOpened (plus windowsOpenedTruncated, windowsOpenedUnverified): windows listed as newly opened for the apps the cell used."#;

/// Compact core TypeScript contract for `screen.run` attached by default to `goat_describe`
/// (`<= 2,400 B`), preventing Antigravity's 8 KiB outbound tool-result truncation while retaining
/// every interface, `RefusedResult`, and method signature. Detailed prose is split by `topic`
/// (`"tab"`, `"app"`, `"phone"`, `"errors"`, `"all"`).
pub const SCREEN_TARGET_API_CORE: &str = r#"// screen-target/36. Await calls (max 4 open); return JSON
type ElementHandle={elementHandle:string};
type Target=ElementHandle|number|string|{window:[number,number]}|[number,number]|{role?:string;name:string}|{id:string};
type Done={ok:true;verdict:"confirmed"|"unverifiable"|"suspected_noop";note?:string;warnings?:string[]};
type RefusedResult={ok:false;verdict:"refused";recoverable:true;effectStarted:boolean;nothingSent:boolean;code:string;refusalCode:string;recoveryAction:"retry"|"use_different_tool";reason:string;nextStep:string;nextCall?:string;playbook?:string;retryAfterMs?:number;warnings?:string[];result?};
type Shot={imageRef:string;pixelWidth:number;pixelHeight:number};
// Tier 2/unknown: RefusedResult ({throwOnRefusal:true} throws); Tier 1: ScreenError
interface TargetBase{kind:"app"|"tab";identity:string;capabilities:string[];note?:string;observe(o?);screenshot(o?):Promise<Shot>;click(t,o?);hover(t,o?);type(s,t?,o?);press(k,t?,o?);scroll(t,d,n?);setValue(t,v);drag(a,b,o?);waitFor(c,o?);verify(c);fillSecret(t,r);fillLogin(r,t?,p?)}
interface Tab extends TargetBase{status();claim();keep(r?);goto(u);back();forward();reload();close();select(t,v);read():Promise<object>;fetch(u,o?);fillCard(r,t?);fillOneTimeCode(r,t?);upload(t,f);dialog(a,p?);evaluate(e);logs(o?);emulate(o);network(o?);wsFrames(o?);analyze();waitForFunction(e,o?);pdf(o?);route(p,s);unroute(p?)}
interface App extends TargetBase{menu(path:string[],o?);launch();bringToFront();endForeground();selectText(t,s,o?);selectOption(t,s,o?);windowId?;launched:boolean}
interface Phone{kind:"phone";deviceId?;describe();observe(o?);tap(t,o?);type(t,text);swipe(a,b,o?);scrollUntilVisible(o);pinch(c,s,o?);rotate(c,a,o?);press(b);pressKey(k);listApps(o?);openApp(a);openUrl(u,o?);clipboard(o);assert(c);batch(steps,o?);fillSecret(h,m?,t?);waitFor(s,o?);waitGone(s,o?);waitStable(o?);waitAuth(r,o?);claimControl();releaseControl();releaseHid();emergencyStop(o?)}
declare const screen:{app(q:any):Promise<App>;phone(q?:any):Promise<Phone>;launch(q);menuBarExtras(o?);tab(q):Promise<Tab>;openTab(q):Promise<Tab>;listTabs();discover();contactSheet(shots);state:object;values:object;debug:boolean;cursor:{state();setEnabled(b)}};
// Traps: tab/app.type(text,target), phone.type(target,text), setValue/select/upload(t,v)
// Topics: goat_describe {path:"screen.run",detail:"full",topic:"tab"|"app"|"phone"|"errors"|"all"}"#;

/// Detailed browser / `Tab` topic notes for `goat_describe { path: "screen.run", topic: "tab" }`.
pub const SCREEN_TARGET_API_TAB: &str = r#"// screen.run topic=tab (contract screen-target/36): browser tabs via screen.tab() / screen.openTab(); never screen.app() on web. Reuse a matching tab (screen.discover() / screen.listTabs()) before opening one.
// screen.tab({ tabId } | { url } | { mentionId } | { identity } | a listTabs() entry); target="_blank" / window.open popups list as :popup:<n> (bind the entry or { tabId: entry.tabId }).
// openTab({ url, engine?: "builtin" | "chrome", profile?, profileId? | incognito? }): http(s) only (local files via http://127.0.0.1); no connection throws and closes the tab. profileId: a person-made profile; incognito: true: in-memory, builtin only. engine "chrome": the connected Chrome MV3 extension, no fallback (profile when several).
// The person's tabs: listTabs() marks them owner "unclaimed" (id, site, title). screen.claimTab({ engine: "builtin", tabId, expectedOrigin?, expectedUrl? }) borrows one until the turn ends. Refusals: unclaimed_tab (claim it first), user_in_control, restricted_url, user_owned_tab (close), stale_tab_mention.
// Chrome tabs: screen.listTabs({ engine: "chrome", profile? }) (non-incognito, no untrusted titles); screen.claimTab({ engine: "chrome", tabId, profile?, expectedOrigin?, expectedUrl? }) binds in place. Refusals: extension_not_connected, profile_selection_required, version_mismatch, restricted_url, tab_discarded, user_owned_tab (closed), stale_tab_mention (drift), file_access_not_enabled, unsupported_oopif_upload.
// Locators (chainable .first(), .nth(i), .filter({ hasText })): getByRole(role, { name?: string | RegExp, exact?, checked?, disabled?, expanded?, selected?, pressed?, level?, includeHidden? }), locator, getByText, getByLabel, getByPlaceholder, getByTestId.
// Tab.observe({ diff?, screenshot?, interactiveOnly?, fullPage?, scope?, selector? (= scope), baseObservationId? }): +/~/- diffs after the first; { diff: false } for a full one.
// Condition: { text } (visible text, not title) | { url } (substring, or * glob of the whole URL) | { load: "load" | "domContentLoaded" | "networkIdle" } | { target } | { role, name? } | { download: true | { filename?, url? } } (started after your latest action, 120 s max); target/role also take enabled?, value?, checked?, selected?, state?: "attached" | "detached" | "visible" | "hidden".
// After goto/back/forward/reload the tab acts on the new page. Never click a file input: upload(target, files) (button/label triggers caught via Page.fileChooserOpened). <select>: tab.select(target, value | string[] | { value?, label?, values? }); custom dropdown: click, observe(), click the option.
// Dialogs never block: observe() returns { dialog: { seq, type, message }, recentAlerts? } (auto-accepted alerts in recentAlerts); answer with tab.dialog("accept" | "dismiss", promptText?), never by re-clicking.
// Tab.evaluate(expression): read-only; JS exceptions are evaluation_failed (not unknown_outcome); document.cookie / cookieStore refused unrun (redaction_refused, nothingSent: true).
// Tab.drag(from, to, { steps? }): elements and/or points ([x, y] screenshot or { x, y } CSS viewport), or { from, to, path?, steps? }.
// Tab.screenshot({ scale?, crop?: { x, y, width, height } (CSS), detail?: "high", format?, quality?, dedupe? }), or observe({ screenshot: {...} }): long edge 1280. [x, y]: pixels of the latest picture, never converted. screen.contactSheet({ label: shot }).
// Check typed CJK/autocomplete with observe({ screenshot: true }) before Enter. Canvas/map: click [x, y] from tab.screenshot(); later input retires them (stale_reference).
// A selector matching nothing 2 s after load throws target_missing, nothing sent (waitFor({ target }) waits). click: count 1-3; timeoutMs (5 s); checked clicks a checkbox/radio/switch only when it differs.
// Tab.read({ format?, offset?, maxChars?, scope? }): page text, paginated PDF text. Tab.fetch runs in the page (CORS/CSP; detail cors, csp, dns or network).
// Tab.fillSecret(target | { selector }, secretRef): observed elements/names first, else CSS. Tab.logs({ since }): inclusive ISO 8601. Tab.close(): tabs this agent opened (they need no claim()).
// Tab.emulate({ viewport?: { width, height (100..4096), deviceScaleFactor? (0.5..4), isMobile?, hasTouch? }, colorScheme?, reducedMotion?, offline?, latencyMs? (0..10000) } | { reset: true }): until the cell ends or a person takes the tab; emulate, act and screenshot in one cell.
// Tab.network({ url?, method?, status?, resourceType?, failedOnly?, limit? (1..200) }) / Tab.wsFrames({ url?, direction?, limit? }): newest last; no query values, credentials, bodies or unsafe header values; payload previews masked. Tab.analyze(): { page, timing, endpoints, failures, consoleErrors, dom, storageKeys (names only), emulation }. Both refused (redaction_refused) after a secret fill on the page.
// waitForFunction(expr) read-only; annotatedScreenshot() mark n = element [n]; pdf() -> { path } (refused on a secret or cross-site frame); exportHar() redacted; route(pattern, spec) / unroute() for the cell, never sign-in or payment hosts. More: browser skill references/sites.md."#;

/// Detailed desktop / `App` topic notes for `goat_describe { path: "screen.run", topic: "app" }`.
pub const SCREEN_TARGET_API_APP: &str = r#"// screen.run topic=app (contract screen-target/36): native apps & browser dialogs via screen.app().
// app() without windowId: a running app with one window on screen binds it, never opening another; several windows or processes are ambiguous; for a minimized/hidden window pass windowId from screen.discover().
// A closed app is launched in the background and its first window bound in the same call; a running one is never relaunched (no window throws; windowless macOS apps: app.menu(["File", "New"])).
// Several installed copies: a running one wins, else /Applications; path (launch_path from discover) picks a copy on macOS. bundleId and windowId are preferred camelCase keys (bundle_id / window_id aliases accepted).
// { window: [x, y] }: macOS app window points from window top-left (usable until window moves/resizes); Linux/Windows apps take points only in click as [x, y] screenshot pixels.
// App.screenshot({ scale?, crop?: { x, y, width, height } (window points), detail?: "high", format?, quality?, dedupe?, skipUnchanged? }): long edge 1280. skipUnchanged: { unchanged: true, unchangedFromImageRef } and no picture while the window looks the same. [x, y]: pixels of the latest picture, never converted.
// App Condition: { role?, name?, value?, enabled?, selected? } | { window: "exists" | "gone" | "hidden" }. "gone" is met only when the driver proves the window closed.
// indexedText marks: a switch, checkbox or toggle ends its line with [on] or [off], a selected row, tab or radio button with [selected]; no mark on a toggle = mixed or not reported.
// waitFor({ gone: true, role?, name? }) requires a complete check; else { met: false, reason: "still_present" | "incomplete_read" }. Narrow with { role: "AXStaticText", value } or { name, value }.
// Large windows: call app.observe() before numeric indices in the same cell; app.observe({ depth: 1..10 }) maps to depth with "(+K)" omitted counts; app.observe({ within: n }) shows [n]'s subtree from the same read; app.observe({ after: n }) paginates; app.observe({ mode: "diff", deltaOnly: true }) returns only what changed; app.observe({ query: { role?, name?, text?, id? } }) searches up to 4,096 elements (never top-level text/name).
// Batch decided steps in one app window with Promise.all([...]) to send one GOAT-side group in order; awaiting in a for-loop sends each alone. With strict input guards on, later group members skip after a failed step.
// Bind newly opened windows from res.note ("windows opened [...]"), cell windowsOpened, or next observe().otherWindows (Done has NO windows property): screen.app({ bundleId, windowId }).
// Foreground: ONLY App.press supports delivery_mode / deliveryMode: "foreground" (and NOT with send: true); click/type/setValue/drag/menu reject it unsent. For all other actions or when a covered Chromium/Electron window stops painting its webview, call await app.bringToFront(), act, then await app.endForeground() (request foreground:true via computer_use.request only if strict guards require approval). Under an active bringToFront() lease, supported single-window inputs (click/rightClick/drag/scroll/type/press, and non-macOS setValue; excluding moveCursor, macOS setValue, send:true, and batched steps) that return pre-dispatch background_unavailable auto-escalate once per call to foreground delivery until endForeground(). Yield cooperatively on user_interacting / foreground_user_active (wait retryAfterMs or ~3 s until physical input is idle, then re-observe).
// Modifiers: cmd/option on macOS; ctrl/alt on Windows and Linux. Set macOS pop-up buttons via setValue rather than clicking them open in background. Windows pixel clicks require proven window geometry (stale_basis/stale_reference after move/resize/DPI change -> re-screenshot), and modern non-HMENU apps (WinUI 3/UWP/WPF/Ribbon/Chromium) can refuse app.menu(...) with background_unavailable (recover via UIA observe() controls, shortcuts, or bringToFront()); Linux Wayland may also return background_unavailable (same recovery).
// screen.menuBarExtras({ pid?, owner_pid? }) lists menu bar extras (macOS, read-only; clicking menu bar extras is refused).
// App.selectText (macOS): selects text by number/id/role+name (never point) without modifying value; occurrence/prefix/suffix disambiguate; selection: "text" | "cursor_before" | "cursor_after".
// click/type/press/setValue/drag/menu: waitForSettle: true | { quietMs?: 80, noisyCeilingMs?: 600, timeoutMs?: 1000 } returns once the window is quiet, or at the ceiling while it keeps changing (Done.settle.reason "noisy_ceiling").
// App verify: true reads window list before/after (plus acted element when uniquely named), relisting up to 3x (100 ms apart).
// Another machine: screen.app({ host, bundleId?, name?, windowId? }) binds an app on that trusted machine over Pen 2 (host = its name or device id); later calls on the bound app go there. Its person decides: remoteLiveAccess.desktop off -> live_access_off, view -> reads only (live_access_view_only on input), control -> all; computer use off there -> computer_use_disabled; workers -> remote_app_not_allowed. Secrets never cross machines (remote_secret_refused)."#;

/// Detailed mobile / `Phone` topic notes for `goat_describe { path: "screen.run", topic: "phone" }`.
pub const SCREEN_TARGET_API_PHONE: &str = r#"// screen.run topic=phone (contract screen-target/36): physical iPhone (USB/Wi-Fi), iOS Simulator, and Android / foldable via screen.phone().
// Bind: const phone = await screen.phone() (auto) or await screen.phone(deviceId) / await screen.phone({ deviceId?, device_id?, target?, host? }).
// host: a simulator or emulator on another trusted machine (Pen 2), under its own Remote access for Devices (live_access_off, live_access_view_only; physical phones: remote_physical_phone_refused). Secrets, waitAuth, gestures, openUrl, clipboard, holdMs, coordSpace and emergencyStop({ all: true }) stay on this machine.
// Defaults: simulators, emulators and USB phones start ready for agent control; Wi-Fi phones are read-only until the person enables them. Call phone.claimControl() (0 args) before input.
// ARG-ORDER TRAP: phone.type(target, text) is TARGET FIRST, TEXT SECOND (opposite of tab.type/app.type). target = "@eN" | { ref, snapshotId? } | obs.ref(n) (never { x, y }).
// Methods:
// - phone.describe(): geometry, orientation, lock/control state.
// - phone.observe({ includeMedia?, screenshot?, annotate?, ifChangedSince?, maxElements?, skipUnchanged? }): maxElements 1..512; annotate draws numbered marks on the screenshot (annotated: false: none were drawn); ifChangedSince: an earlier snapshotId, and unchanged: true without elements means its refs still stand; returns { snapshotId, elements, ..., ref(idOrIndex) }. With screenshot: true, skipUnchanged: true a screen that looks the same answers fresh elements, unchanged: true, unchangedFromImageRef and no picture. A cell keeps only its latest screenshot unless you return each or call screen.emitImage(obs).
// - phone.tap(target, { coordSpace?, holdMs? }): a target or { x, y }. For { x, y }: coordSpace "logical" | "screenshot"; holdMs 1..10000 presses and holds (refused on a ref).
// - phone.type(target, text): read back with phone.observe({ screenshot: true }) before submit.
// - phone.swipe({ x, y }, { x, y }, { durationMs?, motion?: "flick" | "place", edge?: "none" | "top" | "bottom" | "left" | "right", coordSpace? }): lasts 60..5000 ms (clamped).
// - phone.scrollUntilVisible({ targetText?, targetRole?, targetRefId?, direction?, maxSwipes?, stepRatio?, movement?, centerTarget?, spinnerGraceMs?, minVisibleRatio?, expectedForegroundBundle? }): needs targetText (or targetRefId); maxSwipes 1..50. { found: true, matchedRef, snapshotId }, then phone.tap(matchedRef); a miss is { found: false, reason }.
// - phone.pinch({ x, y }, scale, { spanPt?, durationMs?, coordSpace? }): scale > 1 zooms in.
// - phone.rotate({ x, y }, angleRadians, { radiusPt?, durationMs?, coordSpace? }).
// - phone.press(button): "home", "lock", "volume_up", "volume_down", "back".
// - phone.pressKey(key): "enter", "delete", "tab" or an iOS chord.
// - phone.listApps({ query?, filter? }): { apps: [{ bundleId, name, version?, kind?, protected? }], total, truncated }. query: a Korean or English name or part of an ID; filter "user" | "system" | "all".
// - phone.openApp(app): bundle/package ID or display name ("토스", "Settings"). ambiguous_app and app_not_found return candidates and send nothing.
// - phone.assert({ text?, gone?, label?, role?, value?, enabled?, foregroundBundle? }): one read, all must hold, else assertion_failed (detail names the condition). Your refs stay valid. Refused on a password screen.
// - phone.openUrl(url, { targetBundleId? }): http(s).
// - phone.clipboard({ action, text?, scope? }): refused by default (clipboard_scope_denied); use phone.type.
// - phone.batch(steps, { expectedForegroundBundle?, finalObserve? }): 1..16 { method, target?, args? }: tap, type, swipe, press, pressKey, openApp, waitFor, waitGone, waitStable, assert, sleep ({ ms } up to 5000), observe; stops at the first failure. Every step is checked and every app name resolved before the first one runs. finalObserve: true or { includeMedia?, screenshot?, annotate?, ifChangedSince?, maxElements? }, returned as finalObservation.
// - phone.fillSecret(handle, mode?: "keypad" | "ax_press" | "text", target?): never echoes. No mode: text with a target or on Android, else keypad. target: the secure field or keypad.
// - phone.waitFor(text, { timeoutMs? }): observes until shown (1..60000, default 5000).
// - phone.waitGone(text, { timeoutMs? }): until gone from an unlocked, uncurtained screen.
// - phone.waitStable({ stableMs?, timeoutMs? }): until the screen stops changing.
// - phone.waitAuth(reason, { timeoutMs? }): hands a locked phone to the person (1000..120000, default 60000).
// - phone.claimControl(): the lease outlives the cell.
// - phone.releaseControl(): also works after a halt; other input (not_run) needs a new cell.
// - phone.releaseHid(): drops the input session.
// - phone.emergencyStop({ all? }): this phone, or every phone here.
// Time: an input needs 10 s of cell time left on a physical phone, 2 s on a virtual one (plus holdMs), else deadline_exceeded unsent.
// Safety & taint_abort: fail-closed on privacy curtain, lock screen, incoming call, AXSecureTextField, FLAG_SECURE. An unknown phone effect aborts the cell with uncatchable abortReason: "taint_abort"; input is refused tainted_session until a fresh phone.observe().
// Main refusals (all: phone-use skill, references/errors.md): privacy_curtain_active, stale_control_epoch, control_locked, control_paused, emergency_stopped, tainted_session, stale_reference, wait_auth_required, wait_auth_pending, incoming_call_active, no_secure_target_detected, ddi_not_mounted, ambiguous_app, app_not_found, device_not_found, invalid_argument, policy_denied."#;

/// Detailed error, verdict, guard, and receipt notes for `goat_describe { path: "screen.run", topic: "errors" }`.
pub const SCREEN_TARGET_API_ERRORS: &str = r#"// screen.run topic=errors (contract screen-target/36): verdicts, RefusedResult, ScreenError, guards, and receipts.
// Done.verdict: "confirmed" (effect proven), "unverifiable" (sent, effect unproven — NEVER confirmation that text/action landed: verify with observe()/waitFor()/readback before claiming success, and never resend blindly), "suspected_noop" (sent, no effect seen; observe if next step depends on it).
// 2-Tier Refusal Pass-Through:
// - Tier 2 operational & unknown/unmapped driver refusals (driver_refused, not_editable, window_not_key, input_busy, control_unsupported, background_unavailable, stale_basis, or any unfamiliar code) return RefusedResult { ok: false, verdict: "refused", recoverable: true, effectStarted, nothingSent, code, refusalCode, recoveryAction, reason, nextStep, nextCall?, playbook?, retryAfterMs?, warnings?, result? } non-throwing by default. Follow res.nextStep, res.nextCall, and references/playbooks/<res.playbook>.md; adapt with click-then-type, setValue, menu/shortcut, or await app.bringToFront() -> act -> await app.endForeground() (under an active bringToFront() lease, pre-dispatch background_unavailable inputs auto-escalate once per call to foreground delivery until endForeground(), never with send: true; never pass click(t, { foreground: true })). On Windows, non-HMENU apps (WinUI 3/WPF/Ribbon/Chromium) can refuse app.menu(...) with background_unavailable: use UIA observe() controls, shortcuts, or bringToFront(). On window_not_key the app's menus and keys need the key window too: call await app.bringToFront(), retry, then await app.endForeground(), or bind a window from res.candidateWindows; do not retry app.menu on that window. On menu_item_disabled (macOS app.menu) the item is off now and the command did not run: never bringToFront() or click the menu for it; observe, then use the window's own control or set up what the command needs. Pass { throwOnRefusal: true } to opt in to throwing ScreenError.
// - Tier 1 hard-blocks (accessibility_denied, screen_recording_denied, automation_denied, stopped_by_person/user_in_control/Esc, app_excluded/private/secret, explicit confirmation/plan-mode guard, Windows UAC/UIPI/Session 0, Linux Wayland portal consent, OS lock screen) and malformed calls throw ScreenError { code, message, nothingSent, effectStarted?, nextStep?, safety?, refused?, detail?, rawCode?, recoveryAction?, retryAfterMs? }.
// - Phone taint_abort: an unverifiable/unknown phone mutation aborts the cell with uncatchable taint_abort (piercing try/catch); re-observe with phone.observe() before retrying.
// - Browser tab errors: evaluation_failed (JS exception in tab.evaluate, NOT unknown_outcome), redaction_refused (document.cookie / cookieStore or sensitive content, nothingSent: true), stale_generation, field_mismatch, params_not_allowed.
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

pub fn entry(name: &str) -> Option<&'static Value> {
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
}
/// Whether this host's agent surface lists `path` (registry and catalog; core::instructions).
pub fn listed(path: &str) -> bool {
    registry().iter().any(|e| e["path"] == path)
}
pub fn version() -> String {
    catalog::fingerprint(catalog::SOURCES)
}
/// Whether `name` is a resource: the part before the first dot of some path.
pub fn is_resource(name: &str) -> bool {
    (registry().iter()).any(|e| e["path"].as_str().and_then(|p| p.split('.').next()) == Some(name))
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
mod listed_contract_schema_shape_tests {
    use super::*;

    fn check(value: &Value, path: &str, problems: &mut Vec<String>) {
        match value {
            Value::Object(object) => {
                if object.contains_key("$ref") {
                    for key in object.keys() {
                        if key != "$ref" && key != "description" {
                            problems.push(format!("{path}: `{key}` beside $ref"));
                        }
                    }
                }
                if object.get("format").is_some_and(Value::is_string)
                    && !(object.get("type") == Some(&json!("integer"))
                        && object.contains_key("minimum")
                        && object.contains_key("maximum"))
                {
                    problems.push(format!("{path}: format without an integer type and bounds"));
                }
                for (key, item) in object {
                    check(item, &format!("{path}/{key}"), problems);
                }
            }
            Value::Array(items) => {
                for (i, item) in items.iter().enumerate() {
                    check(item, &format!("{path}/{i}"), problems);
                }
            }
            _ => {}
        }
    }

    #[test]
    fn generated_request_schemas_fit_the_shape_listed_contract_schema_keeps_exact() {
        for (name, schema) in [
            (
                "ScreenRunRequest",
                goat2_contracts::codegen::schema_value::<goat2_contracts::ScreenRunRequest>(),
            ),
            (
                "CodeRunRequest",
                goat2_contracts::codegen::schema_value::<goat2_contracts::CodeRunRequest>(),
            ),
        ] {
            let mut problems = Vec::new();
            check(&schema, name, &mut problems);
            assert!(problems.is_empty(), "{problems:#?}");
        }
        let mut problems = Vec::new();
        check(
            &json!({"properties": {"a": {"$ref": "#/$defs/A", "maximum": 10}, "n": {"type": "integer", "format": "uint32"}}}),
            "probe",
            &mut problems,
        );
        assert_eq!(problems.len(), 2, "{problems:#?}");
    }

    #[test]
    fn screen_run_guide_matches_a_host_that_refuses_every_invocation_token() {
        let guide = entry("screen.run").expect("screen.run")["guide"]
            .as_str()
            .expect("guide");
        assert!(!guide.contains("runtime-supplied"), "{guide}");
        assert!(guide.contains("Omit invocationToken"), "{guide}");
        assert!(
            guide.contains("screen_invocation_token_unvalidated"),
            "{guide}"
        );
    }
}
