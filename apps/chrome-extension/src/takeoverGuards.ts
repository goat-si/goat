// How GOAT notices that a person takes over: the scripts that watch a page, the frames inside it, what happened while the
// tab was released, and what outlives an update of the extension.

import { judgePage } from "./cdpAllowlist.ts";
import { ISOLATED_WORLD_NAME, OWN_BAR } from "./controlBar.ts";
import type { DebuggerManager } from "./debugger.ts";
import type { AttachedTabRuntime, DebuggerChromeApi } from "./debuggerPolicy.ts";
import type { SessionHelperContext } from "./debuggerSessions.ts";
import type { HumanYieldManager } from "./humanYield.ts";
import type { ClockAdapter } from "./nativePort.ts";
import { BridgeOperationError, isRecord } from "./protocol.ts";

/** How long after an agent command its own presses may still arrive. */
export const AGENT_INPUT_GRACE_MS = 200;
/** How long a press that matches exactly what was sent is still taken for the agent's own. */
export const AGENT_INPUT_ECHO_MS = 1_000;
const MAX_EXPECTED_ECHOES = 32;
/** What takes a tab over. */
const PERSON_INPUT = ["pointerdown", "keydown"];
/** A trusted event the page should see because the agent sent it. */
export type ExpectedInputEcho =
  | { readonly type: "pointerdown" | "wheel"; readonly x: number; readonly y: number }
  | { readonly type: "keydown"; readonly key: string; readonly code: string };

/** The presses an Input.* command causes. null: they cannot be told from the command (a synthesized gesture). */
export function expectedInputEchoes(
  method: string,
  params: Record<string, unknown> = {},
): readonly ExpectedInputEcho[] | null {
  const type = params["type"];
  const at = (point: Record<string, unknown>) => ({ x: Number(point["x"]) || 0, y: Number(point["y"]) || 0 });
  const pointer = (point: Record<string, unknown>): ExpectedInputEcho => ({ type: "pointerdown", ...at(point) });
  switch (method) {
    case "Input.dispatchMouseEvent":
    case "Input.emulateTouchFromMouseEvent":
      return type === "mousePressed" ? [pointer(params)] : type === "mouseWheel" ? [{ type: "wheel", ...at(params) }] : [];
    case "Input.dispatchTouchEvent":
      return type === "touchStart" && Array.isArray(params["touchPoints"])
        ? params["touchPoints"].filter(isRecord).slice(0, MAX_EXPECTED_ECHOES).map(pointer)
        : [];
    case "Input.dispatchKeyEvent":
      return type === "keyDown" || type === "rawKeyDown"
        ? [{ type: "keydown", key: String(params["key"] ?? ""), code: String(params["code"] ?? "") }]
        : [];
    case "Input.dispatchDragEvent":
    case "Input.insertText":
    case "Input.imeSetComposition":
      return [];
    default:
      return null;
  }
}

/** Opens (with the presses the command will cause) or closes the window in which the agent's own input arrives. */
export function buildAgentInputWindowScript(
  active: boolean,
  echoes: readonly ExpectedInputEcho[] | null = null,
): string {
  const opened =
    echoes === null
      ? "globalThis.__goat2AgentInputUnknown = true;"
      : `globalThis.__goat2AgentInputEchoes = [...echoes, ...${JSON.stringify(echoes)}].slice(-${MAX_EXPECTED_ECHOES});`;
  const closed = `if (next === 0) {
      const now = performance.now();
      globalThis.__goat2AgentInputGraceUntil = now + ${AGENT_INPUT_GRACE_MS};
      if (globalThis.__goat2AgentInputUnknown === true) globalThis.__goat2AgentInputUnknownUntil = now + ${AGENT_INPUT_GRACE_MS};
      globalThis.__goat2AgentInputUnknown = false;
      for (const echo of echoes) echo.until ??= now + ${AGENT_INPUT_ECHO_MS};
    }`;
  return `(() => {
    const cur = typeof globalThis.__goat2AgentInputCount === "number" ? globalThis.__goat2AgentInputCount : 0;
    const next = ${active ? "cur + 1" : "Math.max(0, cur - 1)"};
    const echoes = globalThis.__goat2AgentInputEchoes ?? [];
    globalThis.__goat2AgentInputCount = next;
    globalThis.__goat2AgentInputActive = next > 0;
    ${active ? opened : closed}
    return next;
  })()`;
}

/**
 * Resolves on a trusted press or key that is not the agent's own, or on the "Take over" button, and in a popup window on
 * scrolling. During a command and its grace time one press of the kind that was sent counts as the agent's, wherever it
 * lands (zoom moves coordinates). After that only the exact press does, until it expires.
 */
export function buildTrustedInputWatcherScript(isPopup = false): string {
  const types = JSON.stringify(isPopup ? [...PERSON_INPUT, "wheel"] : PERSON_INPUT);
  return `new Promise((resolve) => {
    // The page outlives a detach, and so do its listeners: one from before would use up the agent's own presses. An element
    // of the page with that id would answer to the name as well.
    if (typeof globalThis.__goat2StopWatching === "function") globalThis.__goat2StopWatching();
    // A detach in the middle of a click leaves these set, and they would hide the person's input.
    globalThis.__goat2AgentInputCount = 0;
    globalThis.__goat2AgentInputActive = globalThis.__goat2AgentInputUnknown = false;
    globalThis.__goat2AgentInputEchoes = [];
    globalThis.__goat2PersonActed = false;
    let settled = false;
    const finish = (reason) => {
      if (settled) return;
      settled = true;
      // Read when the debugger comes back: nobody hears the answer while the tab is released.
      globalThis.__goat2PersonActed = reason !== null;
      for (const type of ${types}) window.removeEventListener(type, onTrusted, true);
      globalThis.__goat2ResolveYield = null;
      resolve({ reason });
    };
    const isExact = (echo, event) => echo.type !== "keydown"
      ? Math.abs(echo.x - event.clientX) <= 2 && Math.abs(echo.y - event.clientY) <= 2
      : (echo.key !== "" || echo.code !== "") && (echo.key === "" || echo.key === event.key) && (echo.code === "" || echo.code === event.code);
    const isAgentInput = (event) => {
      const now = performance.now();
      const active = globalThis.__goat2AgentInputActive === true;
      const echoes = (globalThis.__goat2AgentInputEchoes ?? []).filter((echo) => echo.until === undefined || now < echo.until);
      globalThis.__goat2AgentInputEchoes = echoes;
      let index = echoes.findIndex((echo) => echo.type === event.type && isExact(echo, event));
      if (index < 0 && (active || now < (globalThis.__goat2AgentInputGraceUntil ?? 0))) {
        index = echoes.findIndex((echo) => echo.type === event.type);
      }
      if (index >= 0) {
        echoes.splice(index, 1);
        return true;
      }
      return (active && globalThis.__goat2AgentInputUnknown === true) || now < (globalThis.__goat2AgentInputUnknownUntil ?? 0);
    };
    // The press or key that clicks the control bar's button: its click answers, with the button's own reason.
    const startsBarClick = (event) => event.target !== undefined && event.target === ${OWN_BAR}
      && (event.type === "pointerdown" || event.key === "Enter" || event.key === " ");
    const onTrusted = (event) => {
      if (!event || event.isTrusted !== true) return;
      if (isAgentInput(event) || startsBarClick(event)) return;
      finish("trusted_click");
    };
    globalThis.__goat2ResolveYield = finish;
    globalThis.__goat2StopWatching = () => finish(null);
    const listen = () => { for (const type of ${types}) window.addEventListener(type, onTrusted, { capture: true, passive: true }); };
    globalThis.__goat2ListenAgain = () => { if (!settled) listen(); };
    listen();
  })`;
}

/** For a page a script wrote anew, which ends the listeners. What the agent just sent is still expected. */
export const LISTEN_AGAIN_SCRIPT = 'if (typeof globalThis.__goat2ListenAgain === "function") globalThis.__goat2ListenAgain();';

/** A frame inside a page, with the session of the process it lives in when that is not the page's own. */
export interface WatchedFrame {
  readonly frameId: string;
  readonly sessionId?: string;
}

const MAX_WATCHED_FRAMES = 64;
/** Longest a page or frame may take to say which frames it has, or what happened while the tab was released. */
const FRAME_ANSWER_MS = 500;

/** The first trusted input in a frame. The agent's own is told apart here, because a frame does not know what was sent. */
function buildFrameWatcherScript(types: readonly string[]): string {
  return `new Promise((resolve) => {
    if (typeof globalThis.__goat2StopWatching === "function") globalThis.__goat2StopWatching();
    const types = ${JSON.stringify(types)};
    const finish = (type) => {
      for (const each of types) window.removeEventListener(each, onInput, true);
      globalThis.__goat2PersonActed = type !== null;
      resolve(type);
    };
    const onInput = (event) => { if (event.isTrusted === true) finish(event.type); };
    globalThis.__goat2StopWatching = () => finish(null);
    globalThis.__goat2PersonActed = false;
    for (const each of types) window.addEventListener(each, onInput, { capture: true, passive: true });
  })`;
}

/** The frames of a page or of a child session, without the page's own main frame. */
async function framesOf(api: Pick<DebuggerChromeApi, "sendCommand">, tabId: number, sessionId?: string): Promise<readonly WatchedFrame[]> {
  const target = sessionId === undefined ? { tabId } : { tabId, sessionId };
  const answer = await api.sendCommand(target, "Page.getFrameTree").catch(() => undefined);
  const found: WatchedFrame[] = [];
  const add = (tree: unknown, isMain: boolean): void => {
    if (!isRecord(tree) || !isRecord(tree["frame"]) || found.length >= MAX_WATCHED_FRAMES) return;
    const id = tree["frame"]["id"];
    if (!isMain && typeof id === "string") found.push({ frameId: id, ...(sessionId === undefined ? {} : { sessionId }) });
    if (Array.isArray(tree["childFrames"])) for (const child of tree["childFrames"]) add(child, false);
  };
  add(answer?.["frameTree"], sessionId === undefined);
  return found;
}

export interface FrameWatchDeps {
  readonly evaluate: (tabId: number, expression: string, awaitPromise: boolean, frame?: WatchedFrame) => Promise<unknown>;
  readonly onPerson: (tabId: number) => void;
  readonly clock: ClockAdapter;
}

/** Hears a person's input inside the frames of a page, which its own listeners never see. */
export class FrameWatch {
  private readonly deps: FrameWatchDeps;
  private readonly watches = new Map<number, Map<string, symbol>>();
  private readonly agentInput = new Map<number, Array<{ readonly type: string; until: number }>>();
  private readonly popups = new Set<number>();
  private readonly idle = new Set<number>();
  private readonly turns = new Set<number>();
  private readonly opened = new Map<number, number>();

  constructor(deps: FrameWatchDeps) {
    this.deps = deps;
  }

  /** Whether the agent takes a tab it opened for the first time, and nobody looked at it before. Asked once. */
  isUntouched(tabId: number, tab: chrome.tabs.Tab | null): boolean {
    const openedAt = this.opened.get(tabId);
    this.opened.delete(tabId);
    return openedAt !== undefined && tab?.active === false && tab.lastAccessed !== undefined && tab.lastAccessed <= openedAt;
  }

  setPopup(tabId: number, isPopup: boolean): void {
    if (isPopup) this.popups.add(tabId);
    else this.popups.delete(tabId);
  }

  isPopup(tabId: number): boolean {
    return this.popups.has(tabId);
  }

  /** The agent opened the tab in the background. */
  openedByAgent(tabId: number): void {
    this.opened.set(tabId, this.deps.clock.wallNow());
  }

  /** The agent sends input that causes these events. null: any. */
  agentStarts(tabId: number, echoes: readonly ExpectedInputEcho[] | null): void {
    const sent = (this.agentInput.get(tabId) ?? []).filter(({ until }) => this.deps.clock.monoNow() < until);
    const types = echoes === null ? ["any"] : echoes.map(({ type }) => type);
    this.agentInput.set(tabId, [...sent, ...types.map((type) => ({ type, until: Infinity }))].slice(-MAX_EXPECTED_ECHOES));
  }

  agentEnds(tabId: number): void {
    const now = this.deps.clock.monoNow();
    for (const sent of this.agentInput.get(tabId) ?? []) {
      if (sent.until === Infinity) sent.until = now + (sent.type === "any" ? AGENT_INPUT_GRACE_MS : AGENT_INPUT_ECHO_MS);
    }
  }

  private isAgents(tabId: number, type: string): boolean {
    const sent = this.agentInput.get(tabId) ?? [];
    const index = sent.findIndex((each) => (each.type === type || each.type === "any") && this.deps.clock.monoNow() < each.until);
    if (index >= 0 && sent[index]?.type !== "any") sent.splice(index, 1);
    return index >= 0;
  }

  /** Watches a frame until its document goes, the tab is let go or a person acts in it. */
  async watch(tabId: number, frame: WatchedFrame): Promise<void> {
    const watches = this.watches.get(tabId) ?? new Map<string, symbol>();
    if (!watches.has(frame.frameId) && watches.size >= MAX_WATCHED_FRAMES) return;
    this.watches.set(tabId, watches);
    const mine = Symbol(frame.frameId);
    watches.set(frame.frameId, mine);
    const isMine = (): boolean => this.watches.get(tabId)?.get(frame.frameId) === mine;
    const script = buildFrameWatcherScript(this.isPopup(tabId) ? [...PERSON_INPUT, "wheel"] : PERSON_INPUT);
    while (isMine()) {
      const type = resultValue(await this.deps.evaluate(tabId, script, true, frame).catch(() => undefined));
      if (!isMine()) return;
      if (typeof type !== "string") watches.delete(frame.frameId);
      else if (!this.isAgents(tabId, type)) {
        this.stop(tabId);
        this.deps.onPerson(tabId);
      }
    }
  }

  stop(tabId: number): void {
    this.watches.delete(tabId);
  }

  /** The host asked for something in this tab. */
  turnGoesOn(tabId: number): void {
    this.turns.add(tabId);
  }

  /** The tab is let go. In the middle of a turn, because nothing happened, and what the person does now still counts. */
  released(tabId: number): void {
    if (this.turns.has(tabId)) this.idle.add(tabId);
  }

  /** The turn is over: the tab is the person's to use, and nothing they do now stops the next one. */
  forget(tabIds: readonly number[] = [...this.idle, ...this.turns]): void {
    for (const tabId of tabIds) {
      this.idle.delete(tabId);
      this.turns.delete(tabId);
      this.opened.delete(tabId);
    }
  }

  isReleasedIdle(tabId: number): boolean {
    return this.idle.has(tabId);
  }

  /** Whether a person acted in the page or its frames while the tab was released. Their listeners outlive the debugger. */
  async didPersonAct(tabId: number, frames: readonly WatchedFrame[]): Promise<boolean> {
    this.idle.delete(tabId);
    const ask = (frame?: WatchedFrame) => this.deps.evaluate(tabId, "globalThis.__goat2PersonActed === true", false, frame).catch(() => undefined);
    const answers = await Promise.all([undefined, ...frames].map(async (frame) => resultValue(await this.inTime(ask(frame)))));
    return answers.includes(true);
  }

  /** The answer of a page or frame, or nothing from one that stands still: the tab's other commands wait behind it. */
  async inTime<T>(answer: Promise<T>): Promise<T | undefined> {
    let timer: ReturnType<typeof setTimeout> | undefined;
    const late = new Promise<undefined>((resolve) => { timer = this.deps.clock.setTimeout(() => resolve(undefined), FRAME_ANSWER_MS); });
    const first = await Promise.race([answer, late]);
    if (timer !== undefined) this.deps.clock.clearTimeout(timer);
    return first;
  }
}

function resultValue(answer: unknown): unknown {
  return isRecord(answer) && isRecord(answer["result"]) ? answer["result"]["value"] : undefined;
}

/** Runs a script in GOAT's own world of a frame. Chrome returns the same world for a document each time. */
export async function evaluateInFrame(api: DebuggerChromeApi, tabId: number, frame: WatchedFrame, expression: string, awaitPromise: boolean): Promise<unknown> {
  const target = frame.sessionId === undefined ? { tabId } : { tabId, sessionId: frame.sessionId };
  const world = await api.sendCommand(target, "Page.createIsolatedWorld", { frameId: frame.frameId, worldName: ISOLATED_WORLD_NAME, grantUniveralAccess: false });
  const contextId = world?.["executionContextId"];
  if (typeof contextId !== "number") throw new Error("Failed to create isolated world");
  return api.sendCommand(target, "Runtime.evaluate", { contextId, expression, awaitPromise, returnByValue: true });
}

type WatchContext = Pick<SessionHelperContext, "clock" | "api" | "attachedTabs" | "humanYield" | "isAgentLeased" | "markWatched">;

const sessionsOf = (ctx: WatchContext, tabId: number): readonly (string | undefined)[] => [undefined, ...(ctx.attachedTabs.get(tabId)?.childSessions.keys() ?? [])];

/** Hears the person in the frames that the page, or a child session, has now. */
export async function watchFrames(ctx: WatchContext, tabId: number, sessionId?: string): Promise<void> {
  const { api, humanYield } = ctx;
  // After a release the marks its listeners left are read first.
  if (ctx.isAgentLeased?.(tabId) === false || humanYield.frames.isReleasedIdle(tabId)) return;
  const found = await framesOf(api, tabId, sessionId);
  if (ctx.isAgentLeased?.(tabId) === false || humanYield.frames.isReleasedIdle(tabId)) return;
  for (const frame of found) void humanYield.frames.watch(tabId, frame);
}

/** Watches a page whose document is new, and all its frames. */
export async function watchPage(ctx: WatchContext, tabId: number, restored = false): Promise<void> {
  if (ctx.isAgentLeased?.(tabId) === false) return;
  // First, because the page itself may take long to answer.
  for (const sessionId of sessionsOf(ctx, tabId)) void watchFrames(ctx, tabId, sessionId);
  await ctx.humanYield.mountOverlayAndWatch(tabId, restored);
}

/** Starts to watch a tab that was just attached, unless a person acted in it while it was released: then it is theirs. */
export async function watchAttachedTab(ctx: WatchContext, tabId: number): Promise<void> {
  const { api, humanYield } = ctx;
  const { frames } = humanYield;
  const tab = await api.getTab(tabId).catch(() => null);
  const runtime = ctx.attachedTabs.get(tabId);
  // A page that was open before tells its address only when it navigates.
  if (tab?.url && runtime?.mainLoaderId === null) judgePage(runtime, tab.url, ctx.clock.wallNow());
  if (frames.isUntouched(tabId, tab) && runtime?.sensitivePage === null) runtime.messagesSince = 0;
  // What the browser itself says about the page, which cannot notice this. Chrome repeats what it kept.
  await api.sendCommand({ tabId }, "Log.enable").catch(() => {});
  const win = tab ? await api.getWindow(tab.windowId).catch(() => null) : null;
  frames.setPopup(tabId, win?.type === "popup");
  if (ctx.isAgentLeased?.(tabId) === false) return;
  if (frames.isReleasedIdle(tabId)) {
    const known = await Promise.all(sessionsOf(ctx, tabId).map(async (sessionId) => (await frames.inTime(framesOf(api, tabId, sessionId))) ?? []));
    // Not awaited: letting go of the tab waits for this attachment.
    if (await frames.didPersonAct(tabId, known.flat())) return void humanYield.triggerYield(tabId, "trusted_click");
  }
  await watchPage(ctx, tabId);
  if (ctx.attachedTabs.has(tabId) && ctx.isAgentLeased?.(tabId) !== false) ctx.markWatched?.(tabId);
}

/** Watches a frame that is new, or whose document is. An empty one never navigates, and a script that writes a document anew ends its listeners. */
export function watchNewFrame(ctx: WatchContext, runtime: AttachedTabRuntime, sessionId: string | undefined, method: string, params: Record<string, unknown>): void {
  if (ctx.isAgentLeased?.(runtime.tabId) === false) return;
  const frameId = method === "Page.frameAttached" ? params["frameId"] : isRecord(params["frame"]) ? params["frame"]["id"] : undefined;
  if (!/^Page\.(?:frameAttached|frameNavigated|documentOpened)$/u.test(method) || typeof frameId !== "string") return;
  if (frameId !== runtime.mainFrameId) return void ctx.humanYield.frames.watch(runtime.tabId, { frameId, ...(sessionId === undefined ? {} : { sessionId }) });
  if (method === "Page.documentOpened") void ctx.humanYield.listenAgain(runtime.tabId);
}

/** Longest Chrome may take to attach. Longer means the computer slept, and a person may be at the tab now. */
export const ATTACH_DEADLINE_MS = 10_000;

/** Attaches, and lets go again when that took so long that nobody waits for it any more. */
export async function attachInTime(api: DebuggerChromeApi, clock: ClockAdapter, tabId: number, version: string): Promise<void> {
  // The wall clock goes on while the computer sleeps, the other one does not.
  const startedAt = clock.wallNow();
  await api.attach({ tabId }, version);
  if (clock.wallNow() - startedAt <= ATTACH_DEADLINE_MS) return;
  await api.detach({ tabId }).catch(() => {});
  throw new BridgeOperationError({ code: "attach_failed", message: "Chrome took too long to attach to this tab.", nothingSent: true });
}

const KEPT_PAUSES_KEY = "goat2_kept_pauses";
type PauseOwners = { readonly humanYield: HumanYieldManager; readonly debuggerManager: DebuggerManager };

/**
 * Keeps the tabs a person has over an update of the extension, which empties storage.session but not storage.local. Tab
 * ids stay the same until the browser closes.
 */
export class KeptPauses {
  private readonly area: chrome.storage.StorageArea;
  private last = "";
  private readonly recalled = new Set<number>();

  constructor(area: chrome.storage.StorageArea) {
    this.area = area;
  }

  async keep({ humanYield, debuggerManager }: PauseOwners): Promise<void> {
    // Without the ones only a pause of the whole browser took: that is saved by itself, and its end gives them back.
    const paused = humanYield.getPausedTabIds().filter((tabId) => humanYield.isHeldByPerson(tabId));
    const pauses = { paused, canceled: debuggerManager.getUserCanceledTabIds() };
    const text = JSON.stringify(pauses);
    if (this.last === text) return;
    this.last = text;
    await this.area.set({ [KEPT_PAUSES_KEY]: pauses }).catch(() => { this.last = ""; });
  }

  /** A tab that closed meanwhile is nobody's: a pause of it would hold back updates, and nobody could end it. */
  async recall({ humanYield, debuggerManager }: PauseOwners, openTabs: readonly chrome.tabs.Tab[]): Promise<void> {
    const kept = (await this.area.get(KEPT_PAUSES_KEY))[KEPT_PAUSES_KEY];
    if (!isRecord(kept)) return;
    const [paused, canceled] = [kept["paused"], kept["canceled"]].map((ids) => (Array.isArray(ids) ? ids.filter((id): id is number => openTabs.some((tab) => tab.id === id)) : [])) as [number[], number[]];
    humanYield.rehydratePausedTabs(paused);
    debuggerManager.rehydrateUserCanceledTabs(canceled);
    for (const tabId of [...paused, ...canceled]) this.recalled.add(tabId);
  }

  /** The browser itself just started: its tabs only share their ids with the ones that were paused before. */
  drop({ humanYield, debuggerManager }: PauseOwners): void {
    for (const tabId of this.recalled) {
      humanYield.clearTab(tabId);
      debuggerManager.grantUserReconsent(tabId);
    }
    this.recalled.clear();
  }
}

/** What the capture answers within its time, or nothing once a person takes the tab: letting it go waits for this. */
export async function captureInTime<T>(
  { clock, humanYield }: Pick<SessionHelperContext, "clock" | "humanYield">,
  tabId: number,
  timeoutMs: number,
  capture: () => Promise<T>,
): Promise<T | undefined> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const end = new Promise<undefined>((resolve, reject) => {
    humanYield.onTaken.set(tabId, () => resolve(undefined));
    const message = `Screenshot capture timed out after ${timeoutMs}ms (compositor surface unavailable).`;
    timer = clock.setTimeout(() => reject(new BridgeOperationError({ code: "capture_surface_unavailable", message, nothingSent: true })), timeoutMs);
  });
  try {
    return await Promise.race([capture(), end]);
  } finally {
    clock.clearTimeout(timer!);
    humanYield.onTaken.delete(tabId);
  }
}
