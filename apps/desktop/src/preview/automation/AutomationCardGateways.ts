// Card fields inside payment gateway frames. An agent never sees these frames, so a card fill finds them itself. Each one is
// asked, without any value, which parts of a card it shows fields for, and is then sent those parts only. The direct engine
// does the same in crates/goat2-host-screen/src/direct_cdp/{oopif_gateways,ops_fill_gateways}.rs.
import { readFileSync } from "node:fs";
import CARD_GATEWAYS from "@goat2/browser-core/cardGateways.json" with { type: "json" };
import { FILL_WORLD_NAME, type FillInput, type FillRefusal, type FillTarget, type RunFill } from "./AutomationCredentialFill.ts";
import type { DebuggerSend, DomFillOutcome, LiveSession, SessionLookup } from "./AutomationDomHelpers.ts";
import type { AutomationRefusal } from "./AutomationPort.ts";
import { isolatedWorld, readTopFrameId, resolveInWorld } from "./AutomationPortShared.ts";
import { agentPolicyRefusal } from "./browserPolicy.ts";
import type { DomSnapshot } from "./ObservationDraftBuilder.ts";
import type { FlattenedDebugger } from "./OopifRouting.ts";

const CARD_FRAME_SCRIPT = readFileSync(new URL("../../../../../packages/browser-core/src/page-scripts/card_frame.js", import.meta.url), "utf8").trim();
/** How long a frame may take to say which parts it asks for. */
const ASK_MS = 3_000;

type CardParts = Readonly<Partial<Record<"number" | "expiryMonth" | "expiryYear" | "cvc" | "name", string | undefined>>>;
/** A part's key in the arguments of fill_fields.js, and its name in the answer. */
const CARD_PARTS = [["number", "number"], ["expiryMonth", "expMonth"], ["expiryYear", "expYear"], ["cvc", "cvc"], ["name", "name"]] as const;
const PROBE = { ...Object.fromEntries(CARD_PARTS.map(([key]) => [key, ""])), probe: true, seen: true };

/** Opens a session of its own to a frame in another process. The browser knows the address without asking the frame. */
type OpenFrame = (frameId: string) => Promise<{ readonly url: string; readonly send: DebuggerSend }>;
export type WithFrames = <T>(work: (open: OpenFrame) => Promise<T>) => Promise<T>;
type Allowed = <T>(send: () => Promise<T>) => Promise<T>;

/** Lets work talk to frames no command is routed to. listFrames makes Chromium look for them. Each session ends with work. */
export async function withOpenFrames<T>(debuggerOf: FlattenedDebugger, allowed: Allowed, listFrames: () => Promise<void>, work: (open: OpenFrame) => Promise<T>): Promise<T> {
  const opened = new Map<string, string>();
  const onMessage = (_event: unknown, method: string, params: unknown): void => {
    const { sessionId, targetInfo } = (params ?? {}) as { readonly sessionId?: string; readonly targetInfo?: { readonly url?: string } };
    if (method === "Target.attachedToTarget" && sessionId) opened.set(sessionId, targetInfo?.url ?? "");
  };
  const ours: string[] = [];
  let ended = false;
  const close = (sessionId: string) => void debuggerOf.sendCommand("Target.detachFromTarget", { sessionId }).catch(() => undefined);
  let listed: Promise<void> | undefined;
  try {
    return await work(async (frameId) => {
      // Chromium has no target for a frame until it looked for it once.
      await (listed ??= allowed(listFrames).then(() => void (ended || debuggerOf.on("message", onMessage))));
      if (ended) throw new Error("The fill ended before the frame was opened.");
      const { sessionId } = (await allowed(() => debuggerOf.sendCommand("Target.attachToTarget", { targetId: frameId, flatten: true }))) as { readonly sessionId: string };
      if (ended) close(sessionId);
      ours.push(sessionId);
      return { url: opened.get(sessionId) ?? "", send: (method, params) => allowed(() => debuggerOf.sendCommand(method, params, sessionId)) };
    });
  } finally {
    debuggerOf.off("message", onMessage);
    ended = true;
    for (const sessionId of ours) close(sessionId);
  }
}

/** A payment gateway's frame a person can see on the page, and the parts of a card it shows fields for. */
interface CardGateway {
  readonly target: FillTarget;
  readonly origin: string;
  readonly asked: readonly string[];
  readonly x: number;
  readonly y: number;
}
/**
 * left_out: a document around it is not of the card's own https origin, or the page did not put the gateway there itself.
 * unused: it is hidden or takes another kind of card. silent: it is loading or did not say what it asks for. gone: the page
 * took it away while it was looked at, and may have put another one there.
 */
type FoundFrame = CardGateway | "left_out" | "unused" | "silent" | "gone" | null;
interface CardFramePlace {
  readonly src: string;
  readonly shown: boolean;
  readonly gift: boolean;
  readonly x: number;
  readonly y: number;
}

/** Whether a url is on a listed payment gateway, over https and on its usual port. A host the person blocked is not. */
function isCardGateway(address: string): boolean {
  if (!URL.canParse(address)) return false;
  const { protocol, port, hostname } = new URL(address);
  return protocol === "https:" && port === "" && CARD_GATEWAYS.some((host) => hostname === host || hostname.endsWith("." + host)) && agentPolicyRefusal(address) === null;
}

/** What work answers, or null when it fails or takes too long. */
async function answerOf<T>(work: Promise<T>): Promise<T | null> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const late = new Promise<null>((resolve) => (timer = setTimeout(() => resolve(null), ASK_MS)));
  return Promise.race([work.catch(() => null), late]).finally(() => clearTimeout(timer));
}

/** The page's iframes: the element, the frame that holds it, and what it shows when that is in the page's own process. */
async function iframesOf(send: DebuggerSend) {
  const { documents, strings } = (await send("DOMSnapshot.captureSnapshot", { computedStyles: [] })) as DomSnapshot;
  return documents.flatMap(({ frameId, nodes }) => {
    const inside = new Map(nodes.contentDocumentIndex?.index.map((node, at) => [node, documents[nodes.contentDocumentIndex?.value[at] ?? -1]]));
    return (nodes.nodeName ?? []).flatMap((name, node) => {
      if (strings[name] !== "IFRAME") return [];
      const shows = inside.get(node);
      return [{ element: nodes.backendNodeId?.[node] ?? 0, holder: strings[frameId] ?? "", shows: shows && { frameId: strings[shows.frameId] ?? "", url: strings[shows.documentURL] ?? "" } }];
    });
  });
}

/** What the page shows of an iframe. Nothing secret is sent for this. */
async function placeOf(send: DebuggerSend, holder: string, element: number): Promise<CardFramePlace | null> {
  const world = await isolatedWorld(send, holder, FILL_WORLD_NAME);
  const objectId = world === null ? null : await resolveInWorld(send, element, world);
  if (objectId === null) return null;
  try {
    const reply = (await send("Runtime.callFunctionOn", { objectId, functionDeclaration: CARD_FRAME_SCRIPT, returnByValue: true })) as { readonly result?: { readonly value?: CardFramePlace } } | null;
    return reply?.result?.value ?? null;
  } finally {
    await send("Runtime.releaseObject", { objectId }).catch(() => undefined);
  }
}

type Iframe = Awaited<ReturnType<typeof iframesOf>>[number];
interface CardPage {
  readonly tabId: string;
  readonly top: LiveSession;
  /** The page's own origin, which the card belongs to. */
  readonly origin: string;
  readonly runFill: RunFill;
  readonly open: OpenFrame;
}

/** The iframe's document: how to reach it and its live address. */
async function documentOf({ top, open }: CardPage, { element, shows }: Iframe): Promise<{ readonly frameId: string; readonly url: string; readonly send: DebuggerSend }> {
  if (shows) return { ...shows, send: top.send };
  const { node } = (await top.send("DOM.describeNode", { backendNodeId: element })) as { readonly node: { readonly frameId: string } };
  return { frameId: node.frameId, ...(await open(node.frameId)) };
}

/** A frame that is still loading or does not answer, when the page shows it and means a gateway by it, or does not answer itself. */
async function silentGateway({ top }: CardPage, { holder, element }: Iframe): Promise<"silent" | "gone" | null> {
  const asked = await answerOf(placeOf(top.send, holder, element).then((place) => ({ place }), () => ({ place: null })));
  if (asked === null) return "silent";
  if (asked.place === null) return "gone";
  return asked.place.shown && isCardGateway(asked.place.src) ? "silent" : null;
}

/** A sandboxed frame has the gateway's address and no origin. One that went elsewhere has another address by now. */
async function isSandboxed(send: DebuggerSend, frameId: string, origin: string): Promise<boolean> {
  const contextId = await isolatedWorld(send, frameId, FILL_WORLD_NAME);
  const reply = (await send("Runtime.evaluate", { contextId, expression: "self.origin === 'null' && location.origin", returnByValue: true })) as { readonly result?: { readonly value?: unknown } };
  return contextId !== null && reply.result?.value === origin;
}

async function lookAt(page: CardPage, iframe: Iframe): Promise<FoundFrame> {
  const { frameId, url, send } = await documentOf(page, iframe);
  if (!isCardGateway(url)) return /^(?:$|about:)/u.test(url) ? silentGateway(page, iframe) : null;
  const origin = new URL(url).origin;
  // The browser says who is around the frame. No list means that every document there has the frame's own origin.
  const admits = (around: readonly unknown[]) => page.origin.startsWith("https://") && (around.length === 0 ? [origin] : around).every((each) => each === page.origin);
  const target = { session: { ...page.top, send }, frameId, admits };
  const answer = await page.runFill({ tabId: page.tabId, backendNodeId: undefined, frameId, args: { ...PROBE, kind: "card", origin } }, target);
  if (answer === "top_origin_mismatch" || (answer === "origin_mismatch" && (await isSandboxed(send, frameId, origin)))) return "left_out";
  const place = await placeOf(page.top.send, iframe.holder, iframe.element);
  if (place === null) return "gone";
  if (!place.shown || place.gift) return "unused";
  if (!isCardGateway(place.src)) return "left_out";
  return answer === null || typeof answer === "string" ? "silent" : { target, origin, asked: answer.filledFields, x: place.x, y: place.y };
}

/** The payment gateway frames of the page, or null when it is not known which there are. Looks again when one went away. */
async function cardGateways(page: CardPage, again = true): Promise<FoundFrame[] | null> {
  const iframes = await iframesOf(page.top.send).catch(() => null);
  if (iframes === null) return null;
  const found = await Promise.all(iframes.map(async (iframe) => {
    const looked = await answerOf(lookAt(page, iframe).then((found) => ({ found })));
    return looked ? looked.found : silentGateway(page, iframe);
  }));
  if (!found.includes("gone")) return found;
  return again ? cardGateways(page, false) : null;
}

/**
 * The frames that take the card, the one with the number first, or "page" when the page's own form takes it alone. near: the
 * form this fill types into has a field for the number. anywhere: any form of the page has one.
 */
function chooseForm(found: readonly FoundFrame[], near: boolean, anywhere: boolean): readonly CardGateway[] | "page" | "top_origin_mismatch" | "card_form_unclear" {
  const gateways = found.filter((each) => each !== null && typeof each === "object").sort((a, b) => a.y - b.y || a.x - b.x);
  const [first, second] = gateways.filter(({ asked }) => asked.includes("number"));
  if (found.includes("left_out") && !near && !anywhere && gateways.every(({ asked }) => asked.length === 0)) return "top_origin_mismatch";
  if (near && !first) return "page";
  // Another form than the one the person looks at could take the card.
  if (near || anywhere || !first || second) return "card_form_unclear";
  return [first, ...gateways.filter((each) => each !== first && each.origin === first.origin)];
}

/** Takes the parts these frames ask for out of the card. Each part goes to one frame. */
function sliceCard(card: CardParts, gateways: readonly CardGateway[]) {
  const left: { -readonly [Key in keyof CardParts]: CardParts[Key] } = { ...card };
  const slices = gateways.map(({ target, origin, asked }) => {
    const slice: typeof left = {};
    for (const [key, name] of CARD_PARTS) {
      if (!asked.includes(name) || left[key] === undefined) continue;
      slice[key] = left[key];
      delete left[key];
    }
    return { target, args: { ...slice, kind: "card" as const, origin, seen: true } };
  });
  return { left: Object.values(left).some((part) => part !== undefined) ? left : null, slices };
}

/** Whether a probe of the page found a field for the number, or why the fill ends here. */
function asksForNumber(answer: DomFillOutcome | FillRefusal): boolean | FillRefusal {
  if (answer === "unknown_after_effect") return "card_form_unclear";
  if (answer === null || typeof answer === "string") return answer === "field_mismatch" ? false : answer;
  return answer.filledFields.includes("number");
}

/**
 * A stop, the deadline or the loss of the tab can land while the page and its frames are read, so a fill asks mayType right
 * before it types. claim answers why a gateway's origin may not take the card, or how to fence it.
 */
export function lastCheck(live: () => object | AutomationRefusal, expired: () => boolean, late: AutomationRefusal, claim: (gateway: string) => Promise<AutomationRefusal | (() => void)>) {
  const stop: { why?: AutomationRefusal } = {};
  const mayType = async (gateway?: string): Promise<boolean> => {
    const fence = gateway === undefined ? () => undefined : await claim(gateway);
    const last = live();
    if (typeof fence !== "function") stop.why = fence;
    else if (expired()) stop.why = late;
    else if ("kind" in last) stop.why = last;
    else fence();
    return stop.why === undefined;
  };
  /** Why nothing was typed, when that is what the fill answered. */
  const stopped = (answer: DomFillOutcome | FillRefusal) => (answer === "stopped" ? stop.why : undefined);
  return { stopped, mayType };
}

/** Types a card into the page and into the frames of one payment gateway. */
export async function runCardFill(
  deps: { readonly sessionFor: SessionLookup; readonly runFill: RunFill; readonly mayType: ((gateway?: string) => Promise<boolean>) | undefined },
  input: FillInput,
  card: CardParts,
): Promise<DomFillOutcome | FillRefusal> {
  const { sessionFor, runFill, mayType } = deps;
  const fillPage = (args: Readonly<Record<string, string | boolean | undefined>>, backendNodeId = input.backendNodeId) => runFill({ ...input, backendNodeId, args: { ...input.args, ...args } });
  // The person can stop the fill while the frames are read, and between two of them.
  const typing = { mayType: mayType && (() => mayType()) };
  const typeInPage = (args: Readonly<Record<string, string | boolean | undefined>>) => runFill({ ...input, ...typing, args: { ...input.args, ...args } });
  const top = await sessionFor(input.tabId);
  if (top === null || typeof top === "string") return top;
  const topFrameId = await readTopFrameId(top.send).catch(() => null);
  if (!top.withFrames || (input.frameId !== undefined && input.frameId !== topFrameId)) return typeInPage(card);
  return top.withFrames(async (open) => {
    const found = await cardGateways({ tabId: input.tabId, top, origin: input.args.origin, runFill, open });
    if (found === null || found.includes("silent")) return "card_form_unclear";
    if (found.every((each) => each === null)) return typeInPage(card);
    const near = asksForNumber(await fillPage(PROBE));
    if (typeof near !== "boolean") return near;
    const anywhere = asksForNumber(await runFill({ ...input, backendNodeId: undefined, args: { ...input.args, ...PROBE, wide: true } }));
    if (typeof anywhere !== "boolean") return anywhere;
    const chosen = chooseForm(found, near, anywhere);
    if (chosen === "page") return typeInPage({ ...card, seen: true });
    if (typeof chosen === "string") return chosen;
    if (mayType && !(await mayType(chosen[0]?.origin))) return "stopped";
    const { left, slices } = sliceCard(card, chosen);
    const typed = new Set<string>();
    if (left) {
      const answer = await typeInPage({ ...left, seen: true, rest: true });
      if (answer === null || typeof answer === "string") return answer;
      for (const name of answer.filledFields) typed.add(name);
    }
    for (const { target, args } of slices) {
      const answer = await runFill({ tabId: input.tabId, backendNodeId: undefined, frameId: target.frameId, args, ...typing }, target);
      if (answer === "unknown_after_effect" || (answer === "stopped" && typed.size === 0)) return answer;
      if (answer === "stopped") break;
      // Any other refusal means that nothing was typed there.
      if (answer !== null && typeof answer === "object") for (const name of answer.filledFields) typed.add(name);
    }
    const wanted = CARD_PARTS.filter(([key]) => card[key] !== undefined).map(([, name]) => name);
    return { delivery: typed.size === 0 ? "none" : typed.size < wanted.length ? "partial" : "complete", filledFields: wanted.filter((name) => typed.has(name)) };
  });
}
