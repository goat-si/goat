/**
 * The one-line title and outcome of a screen cell's timeline row, from facts the server saw while
 * the cell ran. Only a fixed verb vocabulary, shortcut labels, app names and registrable domains
 * reach it: never typed text, values, window or element names, URL paths, or the cell's source.
 *
 * @module ScreenCellRow
 */
import { localizeDurationText } from "../durationText.ts";
import { webT, type WebLocale, type WebTranslationKey } from "../i18n/index.ts";
import "../i18n/groups/workerSteps.ts";

// Facts must come from host receipts, not from the cell's source or an input summary.
type ScreenMethod = string;
type ScreenEffectReceipt = {
  callId: number;
  method: ScreenMethod;
  category: "confirmed" | "partial" | "unverifiable" | "suspected_noop" | "refused" | "unknown_outcome";
  observedEffect?: { state: string } | undefined;
};

export type ScreenCellEnd = "completed" | "failed" | "stopped" | "deadline" | "limit" | "unknown";

const TITLE_MAX = 160;
export const INPUT_TITLE_MAX = 80;
const APP_NAME_MAX = 40;

const NAMED_KEYS = new Map(
  [
    "Enter",
    "Return",
    "Tab",
    "Escape",
    "Backspace",
    "Delete",
    "Space",
    "Home",
    "End",
    "PageUp",
    "PageDown",
    "Up",
    "Down",
    "Left",
    "Right",
    ...Array.from({ length: 24 }, (_, index) => `F${index + 1}`),
  ].map((name) => [name.toLowerCase(), name]),
);
const KEY_ALIASES: Readonly<Record<string, string>> = {
  esc: "Escape",
  arrowup: "Up",
  arrowdown: "Down",
  arrowleft: "Left",
  arrowright: "Right",
  " ": "Space",
};
// Tabs name modifiers as DOM keys, apps as the driver's words (ScreenTargetPrelude __keys).
const MODIFIERS: Readonly<Record<string, string>> = {
  meta: "cmd",
  command: "cmd",
  cmd: "cmd",
  control: "ctrl",
  ctrl: "ctrl",
  alt: "alt",
  option: "alt",
  shift: "shift",
};
const MODIFIER_ORDER = ["cmd", "ctrl", "alt", "shift"];

/**
 * How a key press is named on its row, or undefined when it could be text: a named key with any
 * modifiers, or one character only with cmd or ctrl and no alt (shift+a and option+e type text).
 */
export function shortcutLabel(arg: unknown): string | undefined {
  if (typeof arg !== "object" || arg === null) return undefined;
  const { key, modifiers } = arg as { readonly key?: unknown; readonly modifiers?: unknown };
  if (typeof key !== "string" || key.length === 0 || key.length > 16) return undefined;
  const mods = new Set<string>();
  for (const raw of Array.isArray(modifiers) ? modifiers : []) {
    const mod = typeof raw === "string" ? MODIFIERS[raw.toLowerCase()] : undefined;
    if (mod === undefined) return undefined;
    mods.add(mod);
  }
  const prefix = MODIFIER_ORDER.filter((mod) => mods.has(mod));
  const named = KEY_ALIASES[key.toLowerCase()] ?? NAMED_KEYS.get(key.toLowerCase());
  if (named !== undefined) return [...prefix, named].join("+");
  const shortcut =
    /^[\x21-\x7e]$/u.test(key) && (mods.has("cmd") || mods.has("ctrl")) && !mods.has("alt");
  return shortcut ? [...prefix, key.toLowerCase()].join("+") : undefined;
}

// TLDs whose names are registered at the second level, so their last two labels are a
// registrable domain (or a public suffix) and never a subdomain someone made up.
const SECOND_LEVEL_TLDS = new Set(
  "com org net io dev app ai co me xyz info edu gov de fr nl ch se no fi dk it es pl cz ca us eu".split(
    " ",
  ),
);

/** The page a tab showed, as its registrable domain; anything not provably one is a "web page". */
export function siteSubject(pageUrl: string, locale?: WebLocale): string {
  const webPage = webT("workerSteps.screen.webPage", undefined, locale);
  let host: string;
  try {
    host = new URL(pageUrl).hostname.toLowerCase().replace(/^\[|\]$/gu, "");
  } catch {
    return webPage;
  }
  if (host === "localhost" || host.endsWith(".localhost") || host === "::1") return "localhost";
  if (/^127(?:\.\d{1,3}){3}$/u.test(host)) return "localhost";
  if (host.includes(":") || /^\d{1,3}(?:\.\d{1,3}){3}$/u.test(host)) return webPage;
  const labels = host.split(".").filter((label) => label.length > 0);
  const tld = labels.at(-1);
  return labels.length >= 2 && tld !== undefined && SECOND_LEVEL_TLDS.has(tld)
    ? labels.slice(-2).join(".")
    : webPage;
}

/** An app as its row names it: its display name on one line, or "app". */
export function appSubject(label: {
  readonly bundleId?: string | undefined;
  readonly name?: string | undefined;
}, locale?: WebLocale): string {
  const name = (label.name ?? label.bundleId ?? "").replace(/\s+/gu, " ").trim();
  if (name.length === 0 || /[\u0000-\u001f\u007f-\u009f\\/]/u.test(name)) return webT("workerSteps.screen.app", undefined, locale);
  return name.length > APP_NAME_MAX ? `${name.slice(0, APP_NAME_MAX - 1)}…` : name;
}

/**
 * A one-line agent title with something to show: no line or paragraph separator of any kind.
 * Plain ECMA syntax, since providers check the advertised JSON Schema pattern themselves; the
 * separators repeat beside \s because Go's \s omits them.
 */
export const INPUT_TITLE =
  /^[^\n\v\f\r\u0085\u2028\u2029]*[^\s\v\u0085\u2028\u2029][^\n\v\f\r\u0085\u2028\u2029]*$/u;

/** The title an agent gave a cell: one line, at most 80 characters, not only spaces. */
export function inputTitle(value: unknown): string | undefined {
  return typeof value === "string" && value.length <= INPUT_TITLE_MAX && INPUT_TITLE.test(value)
    ? value.trim()
    : undefined;
}

/** The fixed words for what a screen call did, by the host's own English word (goat2-contracts screen_call_verb). */
const ACTION_KEYS = {
  observe: "workerSteps.screen.action.observe",
  click: "workerSteps.screen.action.click",
  "right-click": "workerSteps.screen.action.rightClick",
  hover: "workerSteps.screen.action.hover",
  drag: "workerSteps.screen.action.drag",
  scroll: "workerSteps.screen.action.scroll",
  type: "workerSteps.screen.action.type",
  "press key": "workerSteps.screen.action.pressKey",
  "set value": "workerSteps.screen.action.setValue",
  focus: "workerSteps.screen.action.focus",
  launch: "workerSteps.screen.action.launch",
  open: "workerSteps.screen.action.open",
  reload: "workerSteps.screen.action.reload",
  back: "workerSteps.screen.action.back",
  forward: "workerSteps.screen.action.forward",
  "close tab": "workerSteps.screen.action.closeTab",
  select: "workerSteps.screen.action.select",
  "select text": "workerSteps.screen.action.selectText",
  menu: "workerSteps.screen.action.menu",
  fetch: "workerSteps.screen.action.fetch",
  dialog: "workerSteps.screen.action.dialog",
  upload: "workerSteps.screen.action.upload",
  evaluate: "workerSteps.screen.action.evaluate",
  "fill secret": "workerSteps.screen.action.fillSecret",
  emulate: "workerSteps.screen.action.emulate",
  tap: "workerSteps.screen.action.tap",
  swipe: "workerSteps.screen.action.swipe",
  press: "workerSteps.screen.action.press",
  "open app": "workerSteps.screen.action.openApp",
  "claim control": "workerSteps.screen.action.claimControl",
  "release control": "workerSteps.screen.action.releaseControl",
  stop: "workerSteps.screen.action.stop",
  "release input": "workerSteps.screen.action.releaseInput",
  "select option": "workerSteps.screen.action.selectOption",
  batch: "workerSteps.screen.action.batch",
} as const satisfies Readonly<Record<string, WebTranslationKey>>;

type ScreenAction = keyof typeof ACTION_KEYS;
const METHOD_ACTIONS: Readonly<Record<ScreenMethod, ScreenAction | null>> = {
  list_apps: "observe",
  list_windows: "observe",
  list_menu_bar_extras: "observe",
  bind_app: null,
  get_window_state: "observe",
  get_accessibility_tree: "observe",
  verify_state: "observe",
  screenshot: "observe",
  click: "click",
  right_click: "right-click",
  hover: "hover",
  drag: "drag",
  scroll: "scroll",
  type_text: "type",
  press_key: "press key",
  set_value: "set value",
  bring_to_front: "focus",
  launch_app: "launch",
  end_foreground: null,
  list_tabs: "observe",
  select_tab: null,
  open_tab: "open",
  claim_tab: null,
  keep_tab: null,
  navigate_tab: "open",
  reload_tab: "reload",
  back_tab: "back",
  forward_tab: "forward",
  close_tab: "close tab",
  observe: "observe",
  tab_status: "observe",
  read_page: "observe",
  select: "select",
  select_text: "select text",
  wait_for: "observe",
  find_text: "observe",
  invoke_menu: "menu",
  fetch_tab: "fetch",
  tab_dialog: "dialog",
  tab_upload: "upload",
  tab_evaluate: "evaluate",
  tab_fill_secret: "fill secret",
  tab_fill_login: "fill secret",
  tab_fill_card: "fill secret",
  tab_fill_one_time_code: "fill secret",
  tab_logs: "observe",
  tab_emulate: "emulate",
  tab_network: "observe",
  tab_ws_frames: "observe",
  tab_analyze: "observe",
  phone_bind: "observe",
  phone_describe: "observe",
  phone_observe: "observe",
  phone_tap: "tap",
  phone_type: "type",
  phone_swipe: "swipe",
  phone_press: "press",
  phone_press_key: "press key",
  phone_open_app: "open app",
  phone_fill_secret: "fill secret",
  phone_claim_control: "claim control",
  phone_release_control: "release control",
  phone_emergency_stop: "stop",
  phone_release_hid: "release input",
  phone_wait_for: "observe",
  phone_wait_gone: "observe",
  phone_wait_stable: "observe",
  phone_wait_auth: "observe",
};

/** A screen action word in the person's language; a word outside the fixed vocabulary stays as the host sent it. */
export function screenActionLabel(action: string, locale?: WebLocale): string {
  return Object.hasOwn(ACTION_KEYS, action) ? webT(ACTION_KEYS[action as ScreenAction], undefined, locale) : action;
}

const CATEGORIES: ReadonlyArray<readonly [ScreenEffectReceipt["category"], WebTranslationKey]> = [
  ["confirmed", "workerSteps.screen.count.confirmed"],
  ["partial", "workerSteps.screen.count.partial"],
  ["unverifiable", "workerSteps.screen.count.unverifiable"],
  ["suspected_noop", "workerSteps.screen.count.noop"],
  ["refused", "workerSteps.screen.count.refused"],
  ["unknown_outcome", "workerSteps.screen.count.unknown"],
];

const OUTCOME_KEYS: Readonly<Record<string, WebTranslationKey>> = {
  confirmed: "workerSteps.screen.outcome.confirmed",
  partial: "workerSteps.screen.outcome.partial",
  unverifiable: "workerSteps.screen.outcome.unverifiable",
  "suspected no-op": "workerSteps.screen.outcome.noop",
  suspected_noop: "workerSteps.screen.outcome.noopCode",
  refused: "workerSteps.screen.outcome.refused",
  unknown: "workerSteps.screen.outcome.unknown",
  unknown_outcome: "workerSteps.screen.outcome.unknownCode",
  failed: "workerSteps.screen.outcome.failed",
  stopped: "workerSteps.screen.outcome.stopped",
  deadline: "workerSteps.screen.outcome.deadline",
  limit: "workerSteps.screen.outcome.limit",
  resource_exhausted: "workerSteps.screen.outcome.limitCode",
  completed: "workerSteps.screen.outcome.completed",
  running: "workerSteps.screen.outcome.running",
  pending: "workerSteps.screen.outcome.pending",
};

/** An outcome or status word in the person's language; an unlisted one stays as the host sent it. */
export function screenOutcomeLabel(outcome: string, locale?: WebLocale): string {
  const key = Object.hasOwn(OUTCOME_KEYS, outcome) ? OUTCOME_KEYS[outcome] : undefined;
  return key === undefined ? outcome : webT(key, undefined, locale);
}

/** A bound target as its row names it: the host's "web page" for an unnameable site in the person's language. */
export function screenSubjectLabel(label: string, locale?: WebLocale): string {
  return label === "web page" ? webT("workerSteps.screen.webPage", undefined, locale) : label;
}

const seconds = (ms: number, locale?: WebLocale) => localizeDurationText(`${Number((ms / 1000).toFixed(1))} s`, locale);
const duration = (ms: number, locale?: WebLocale) =>
  ms < 1000 ? localizeDurationText(`${Math.max(0, Math.round(ms))} ms`, locale) : seconds(ms, locale);

export interface ScreenCellFacts {
  readonly receipts: ReadonlyArray<
    Pick<ScreenEffectReceipt, "callId" | "method" | "category" | "observedEffect">
  >;
  /** Shortcut labels of the cell's key presses, by call id. */
  readonly keys: ReadonlyMap<number, string>;
  /** Safe subjects in first-use order, and how many distinct ones the cell touched. */
  readonly subjects: readonly string[];
  readonly subjectCount: number;
  readonly end: ScreenCellEnd;
  readonly wallMs: number;
  readonly durationMs: number;
}

const endTag = (facts: ScreenCellFacts, locale: WebLocale | undefined) => {
  switch (facts.end) {
    case "completed":
      return undefined;
    case "deadline":
      return webT("workerSteps.screen.deadlineAfter", { duration: seconds(facts.wallMs, locale) }, locale);
    case "unknown":
      return webT("workerSteps.screen.unknownOutcome", undefined, locale);
    default:
      return screenOutcomeLabel(facts.end, locale);
  }
};

/** A cell's row title, `<subjects> · <actions>[ · <tags>]`, or none when it named nothing. */
export function screenCellTitle(facts: ScreenCellFacts, locale?: WebLocale): string | undefined {
  const counts = new Map<string, number>();
  let observed = false;
  for (const receipt of facts.receipts) {
    const action = Object.hasOwn(METHOD_ACTIONS, receipt.method) ? METHOD_ACTIONS[receipt.method] : null;
    if (action === "observe") observed = true;
    else if (action != null) {
      const key = receipt.method === "press_key" ? facts.keys.get(receipt.callId) : undefined;
      const verb =
        key === undefined ? screenActionLabel(action, locale) : webT("workerSteps.screen.pressNamed", { key }, locale);
      counts.set(verb, (counts.get(verb) ?? 0) + 1);
    }
  }
  const verbs = [...counts].slice(0, 3).map(([verb, n]) => (n > 1 ? `${verb} ×${n}` : verb));
  const actions = verbs.length > 0 ? verbs.join(", ") : observed ? screenActionLabel("observe", locale) : undefined;
  const refused = facts.receipts.filter((receipt) => receipt.category === "refused").length;
  const tags = [
    endTag(facts, locale),
    refused > 0 ? webT("workerSteps.screen.count.refused", { count: refused }, locale) : undefined,
  ].filter(
    (tag) => tag !== undefined,
  );
  const compose = (subjects: string | undefined) =>
    [subjects, actions, ...tags].filter((part) => part !== undefined).join(" · ");
  if (facts.subjects.length === 0 && actions === undefined) return undefined;
  const more = (shown: number) =>
    facts.subjectCount > shown ? ` +${facts.subjectCount - shown}` : "";
  const full = compose(
    facts.subjects.length === 0
      ? undefined
      : `${facts.subjects.slice(0, 2).join(" + ")}${more(Math.min(2, facts.subjects.length))}`,
  );
  if (full.length <= TITLE_MAX) return full;
  const short = compose(
    facts.subjects[0] === undefined ? undefined : `${facts.subjects[0]}${more(1)}`,
  );
  return short.length <= TITLE_MAX ? short : `${short.slice(0, TITLE_MAX - 1)}…`;
}

/** Every receipt by outcome, zeros left out, then how long the cell took. */
export function screenCellSummary(facts: ScreenCellFacts, locale?: WebLocale): string {
  const parts = CATEGORIES.flatMap(([category, key]) => {
    const n = facts.receipts.filter((receipt) => receipt.category === category).length;
    return n > 0 ? [webT(key, { count: n }, locale)] : [];
  });
  for (const [state, key] of [
    ["change_seen", "workerSteps.screen.count.changeSeen"],
    ["no_change_seen", "workerSteps.screen.count.noChangeSeen"],
  ] as const) {
    const n = facts.receipts.filter((receipt) => receipt.observedEffect?.state === state).length;
    if (n > 0) parts.push(webT(key, { count: n }, locale));
  }
  return [...parts, duration(facts.durationMs, locale)].join(" · ");
}

/**
 * Project trusted host receipts to the v1 title, outcome summary and an honest compact status. `outcome` is the host's
 * word (screenOutcomeLabel names it); the texts are in the interface language, or in `locale` when a render passes it.
 */
export function screenRunPresentation(meta: import("@goat2/contracts-rs").ScreenRunMeta, locale?: WebLocale): { title: string; outcome: string | undefined; summary: string; duration: string } {
  const calls = meta.calls ?? [];
  const end: ScreenCellEnd = meta.status === "resource_exhausted" ? "limit" :
    meta.status === "completed" || meta.status === "failed" || meta.status === "stopped" || meta.status === "deadline" ? meta.status : "unknown";
  const subjects = [...new Set(calls.flatMap((call) => call.subject ? [screenSubjectLabel(call.subject.label, locale)] : []))];
  if (subjects.length === 0) subjects.push(...(meta.targets ?? []).map((target) => screenSubjectLabel(target.label, locale)));
  const facts: ScreenCellFacts = {
    receipts: calls.map((call, callId) => ({ callId, method: call.method, category:
      call.outcome === "confirmed" || call.outcome === "partial" || call.outcome === "unverifiable" || call.outcome === "suspected_noop" || call.outcome === "refused" || call.outcome === "unknown_outcome" ? call.outcome : "unknown_outcome" })),
    keys: new Map(calls.flatMap((call, index) => call.shortcut ? [[index, call.shortcut] as const] : [])),
    subjects, subjectCount: subjects.length, end, wallMs: meta.durationMs ?? 0, durationMs: meta.durationMs ?? 0,
  };
  const computed = calls.length ? screenCellTitle(facts, locale) : undefined;
  const named = inputTitle(meta.title) ?? computed ?? meta.steps?.join(", ") ?? "Screen tool";
  const title = named === "Screen tool" ? webT("workerSteps.screen.tool", undefined, locale) : named;
  const outcome = meta.errorCode ?? (meta.status && meta.status !== "completed" && meta.status !== "running" ? meta.status :
    calls.some((c) => c.outcome === "unknown" || c.outcome === "unknown_outcome") ? "unknown" :
    calls.some((c) => c.outcome === "partial") ? "partial" :
    calls.some((c) => c.outcome === "failed") ? "failed" :
    calls.some((c) => c.outcome === "refused") ? "refused" :
    calls.some((c) => c.outcome === "suspected_noop") ? "suspected no-op" :
    calls.some((c) => c.outcome === "unverifiable") ? "unverifiable" :
    calls.length ? "confirmed" : meta.status === "completed" ? "unknown" : undefined);
  const summary = calls.length > 0 || meta.status === "completed" ? screenCellSummary(facts, locale) : "";
  return { title, outcome, summary, duration: meta.durationMs === undefined ? "" : duration(meta.durationMs, locale) };
}
