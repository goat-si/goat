// Host-only secret, login, and payment-card fill actions for @goat2/browser-helper (FA-P0-1), matching the desktop's
// createSecretFillActions (apps/desktop/src/preview/automation/AutomationSecretFence.ts):
// - every fill runs inside the tab guards' per-(thread, origin) gate, so an evaluate on the same origin can never
//   interleave with it;
// - the live origin, the evaluate taint and the deadline are checked again after every await, and the in-page
//   function checks the frame origin once more before it sets a field;
// - secret values reach the page only as typed Runtime.callFunctionOn call arguments: the in-page functions below
//   are static source, and no request value is ever written into script text;
// - the filled values join the thread's masking set and its delivery fence (deliverySession.ts) before the page is
//   touched, and the post-fill fence is bound to the document's loaderId and navigation history entry before and
//   after the fill (fenced until the tab closes when either is unreadable or the document changed mid-fill).
import { parseTarget, type ScreenTabOutcome } from "./observation.ts";
import type { PageLike } from "./pageAdapter.ts";
import { originOfUrl, readDocIdentity, type DocIdentity, type TabGuardStore } from "./tabGuards.ts";

export interface SecretFillContext {
  readonly tabId: string;
  readonly threadKey: string;
  readonly page: PageLike;
  readonly guards: TabGuardStore;
  readonly requestId: string;
  readonly remainingMs: () => number;
  readonly signal?: AbortSignal;
}

const optNonEmpty = (raw: unknown): string | undefined | null => {
  if (raw === undefined) return undefined;
  if (typeof raw !== "string") return null;
  return raw.length > 0 ? raw : undefined;
};

function refused(reason: string): ScreenTabOutcome {
  return { kind: "refused", reason };
}

function dispatchedOk(requestId: string, value: Record<string, unknown>): ScreenTabOutcome {
  return { kind: "ok", value, receipt: { kind: "dispatched", requestId } };
}

const LOST: ScreenTabOutcome = { kind: "unknown", reason: "lost_channel" };

function normalizeExpectedOrigin(raw: unknown): string | null {
  if (typeof raw !== "string" || raw.length === 0) return null;
  return originOfUrl(raw);
}

function verifyLiveOrigin(page: PageLike, expectedOrigin: string): boolean {
  const actual = originOfUrl(page.url());
  return actual !== null && actual === expectedOrigin;
}

// In-page fill functions. Called with this = the target element (mode "ref") or the document (modes "selector" and
// "none"), and the arguments (expectedOrigin, payload, mode, selector, kind). Each catches its own errors: a throw
// after a field was touched answers "uncertain", never a refusal that would claim nothing was typed.
const IN_PAGE_HELPERS = String.raw`
  var setVal = function (el, val) {
    var proto = el.tagName === "TEXTAREA" ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
    var desc = Object.getOwnPropertyDescriptor(proto, "value");
    if (desc && typeof desc.set === "function") desc.set.call(el, val);
    else el.value = val;
    el.focus();
    el.dispatchEvent(new Event("input", { bubbles: true }));
    el.dispatchEvent(new Event("change", { bubbles: true }));
  };
  var isElement = function (el) { return !!el && el.nodeType === 1 && el.isConnected === true; };
  var anchorOf = function (self, mode, selector) {
    if (mode === "ref") return isElement(self) ? { ok: true, el: self } : { ok: false };
    if (mode === "selector") {
      var found = null;
      try { found = document.querySelector(selector); } catch (e) { return { ok: false }; }
      return isElement(found) ? { ok: true, el: found } : { ok: false };
    }
    return { ok: true, el: null };
  };
`;

const SECRET_FILL_FN = String.raw`function (expectedOrigin, value, mode, selector, kind) {
  var touched = false;
  try {
    if (window.location.origin !== expectedOrigin) return { status: "origin_mismatch" };
    ${IN_PAGE_HELPERS}
    var isUsable = function (el) {
      return isElement(el) && (el.tagName === "INPUT" || el.tagName === "TEXTAREA") && !el.disabled && !el.readOnly;
    };
    var anchor = anchorOf(this, mode, selector);
    if (!anchor.ok) return { status: "field_mismatch" };
    var target = anchor.el;
    if (mode === "none") {
      var active = document.activeElement;
      if (isUsable(active)) target = active;
      else if (kind === "one_time_code") {
        target = document.querySelector('input[autocomplete="one-time-code"], input[name*="otp" i], input[name*="code" i], input[type="tel"], input[type="text"]');
      } else {
        target = document.querySelector('input[type="password"], input[autocomplete*="password" i], input[type="text"], textarea');
      }
    }
    if (!isUsable(target)) return { status: "field_mismatch" };
    touched = true;
    setVal(target, value);
    return { status: "ok", delivery: "complete" };
  } catch (e) {
    return { status: touched ? "uncertain" : "field_mismatch" };
  }
}`;

const LOGIN_FILL_FN = String.raw`function (expectedOrigin, creds, mode, selector) {
  var touched = false;
  try {
    if (window.location.origin !== expectedOrigin) return { status: "origin_mismatch" };
    ${IN_PAGE_HELPERS}
    var isUsable = function (el) { return isElement(el) && el.tagName === "INPUT" && !el.disabled && !el.readOnly; };
    var found = anchorOf(this, mode, selector);
    if (!found.ok) return { status: "field_mismatch" };
    var anchor = found.el;
    var scope = anchor ? ((typeof anchor.closest === "function" ? anchor.closest("form") : null) || anchor) : document;
    var queryWithin = function (sel) {
      if (anchor && scope === anchor && typeof anchor.matches === "function" && anchor.matches(sel)) return anchor;
      return typeof scope.querySelector === "function" ? scope.querySelector(sel) : null;
    };
    var userSel = 'input[autocomplete="username"], input[type="email"], input[name*="user" i], input[name*="email" i], input[name*="login" i], input[type="text"]';
    var passSel = 'input[type="password"], input[autocomplete="current-password"]';
    var filledFields = [];
    if (creds.username) {
      var u = (isUsable(anchor) && anchor.type !== "password" && anchor.matches(userSel) ? anchor : null) || queryWithin(userSel);
      if (isUsable(u)) { touched = true; setVal(u, creds.username); filledFields.push("username"); }
    }
    if (creds.password) {
      var p = (isUsable(anchor) && anchor.matches(passSel) ? anchor : null) || queryWithin(passSel);
      if (isUsable(p)) { touched = true; setVal(p, creds.password); filledFields.push("password"); }
    }
    if (filledFields.length === 0) return { status: "field_mismatch" };
    var wanted = (creds.username ? 1 : 0) + (creds.password ? 1 : 0);
    return { status: "ok", delivery: filledFields.length >= wanted ? "complete" : "partial", filledFields: filledFields };
  } catch (e) {
    return { status: touched ? "uncertain" : "field_mismatch" };
  }
}`;

const CARD_FILL_FN = String.raw`function (expectedOrigin, card, mode, selector) {
  var touched = false;
  try {
    if (window.location.origin !== expectedOrigin) return { status: "origin_mismatch" };
    ${IN_PAGE_HELPERS}
    var isUsable = function (el) { return isElement(el) && el.tagName === "INPUT" && !el.disabled && !el.readOnly; };
    var found = anchorOf(this, mode, selector);
    if (!found.ok) return { status: "field_mismatch" };
    var anchor = found.el;
    var scope = anchor ? ((typeof anchor.closest === "function" ? anchor.closest("form") : null) || anchor) : document;
    var queryWithin = function (sel) {
      if (anchor && scope === anchor && typeof anchor.matches === "function" && anchor.matches(sel)) return anchor;
      return typeof scope.querySelector === "function" ? scope.querySelector(sel) : null;
    };
    var map = [
      ["number", card.number, 'input[autocomplete="cc-number"], input[name*="card" i][name*="num" i], input[name*="cc-number" i]'],
      ["expiryMonth", card.expMonth, 'input[autocomplete="cc-exp-month"], input[name*="exp" i][name*="month" i]'],
      ["expiryYear", card.expYear, 'input[autocomplete="cc-exp-year"], input[name*="exp" i][name*="year" i]'],
      ["cvc", card.cvc, 'input[autocomplete="cc-csc"], input[name*="cvc" i], input[name*="cvv" i], input[name*="csc" i]'],
      ["name", card.name, 'input[autocomplete="cc-name"], input[name*="card" i][name*="name" i]']
    ];
    var filledFields = [];
    var wanted = 0;
    for (var i = 0; i < map.length; i += 1) {
      var key = map[i][0], val = map[i][1], sel = map[i][2];
      if (!val) continue;
      wanted += 1;
      var el = (isUsable(anchor) && anchor.matches(sel) ? anchor : null) || queryWithin(sel);
      if (isUsable(el)) { touched = true; setVal(el, val); filledFields.push(key); }
    }
    if (filledFields.length === 0) return { status: "field_mismatch" };
    return { status: "ok", delivery: filledFields.length >= wanted ? "complete" : "partial", filledFields: filledFields };
  } catch (e) {
    return { status: touched ? "uncertain" : "field_mismatch" };
  }
}`;


type FillStatus =
  | "ok"
  | "origin_mismatch"
  | "field_mismatch"
  | "uncertain"
  | "unavailable"
  | "aborted_pre_effect"
  | "aborted_post_effect";

interface FillResult {
  readonly status: FillStatus;
  readonly delivery?: string;
  readonly filledFields?: ReadonlyArray<string>;
}

type Target =
  | { readonly kind: "none" }
  | { readonly kind: "ref"; readonly backendNodeId: number }
  | { readonly kind: "selector"; readonly selector: string };

function parseOptionalTarget(raw: unknown): Target | null {
  if (raw === undefined) return { kind: "none" };
  const parsed = parseTarget(raw);
  if (!parsed || parsed.kind === "point") return null;
  if (parsed.kind === "ref") return { kind: "ref", backendNodeId: parsed.elementRef.backendNodeId };
  return { kind: "selector", selector: parsed.selector };
}

interface FillPlan {
  readonly fn: string;
  readonly payload: unknown;
  readonly kind: string | null;
  /** Every filled value, for per-reply masking. */
  readonly maskValues: ReadonlyArray<string>;
  /** The values the delivery fence refuses to let out (secret, password, card number and CVC, as on the desktop). */
  readonly fenceValues: ReadonlyArray<string>;
}

function planFill(op: "fill_secret" | "fill_login" | "fill_card", request: Readonly<Record<string, unknown>>): FillPlan | null {
  if (op === "fill_secret") {
    const value = request["value"];
    const kind = request["kind"] ?? "secret";
    if (typeof value !== "string" || value.length === 0 || (kind !== "secret" && kind !== "one_time_code")) return null;
    return { fn: SECRET_FILL_FN, payload: value, kind, maskValues: [value], fenceValues: [value] };
  }
  if (op === "fill_login") {
    const nested =
      typeof request["credentials"] === "object" && request["credentials"] !== null && !Array.isArray(request["credentials"])
        ? (request["credentials"] as Record<string, unknown>)
        : undefined;
    const username = optNonEmpty(request["username"] ?? nested?.["username"]);
    const password = optNonEmpty(request["password"] ?? nested?.["password"]);
    if (username === null || password === null || (!username && !password)) return null;
    return {
      fn: LOGIN_FILL_FN,
      payload: { ...(username !== undefined ? { username } : {}), ...(password !== undefined ? { password } : {}) },
      kind: null,
      maskValues: [password, username].filter((v): v is string => typeof v === "string"),
      fenceValues: password !== undefined ? [password] : [],
    };
  }
  const nested =
    typeof request["card"] === "object" && request["card"] !== null && !Array.isArray(request["card"])
      ? (request["card"] as Record<string, unknown>)
      : undefined;
  const number = optNonEmpty(request["number"] ?? nested?.["number"]);
  const expMonth = optNonEmpty(request["expiryMonth"] ?? request["expMonth"] ?? nested?.["expiryMonth"] ?? nested?.["expMonth"]);
  const expYear = optNonEmpty(request["expiryYear"] ?? request["expYear"] ?? nested?.["expiryYear"] ?? nested?.["expYear"]);
  const cvc = optNonEmpty(request["cvc"] ?? nested?.["cvc"]);
  const name = optNonEmpty(request["name"] ?? nested?.["name"]);
  if (
    number === null ||
    expMonth === null ||
    expYear === null ||
    cvc === null ||
    name === null ||
    (!number && !expMonth && !expYear && !cvc && !name)
  ) {
    return null;
  }
  return {
    fn: CARD_FILL_FN,
    payload: {
      ...(number !== undefined ? { number } : {}),
      ...(expMonth !== undefined ? { expMonth } : {}),
      ...(expYear !== undefined ? { expYear } : {}),
      ...(cvc !== undefined ? { cvc } : {}),
      ...(name !== undefined ? { name } : {}),
    },
    kind: null,
    maskValues: [number, cvc, expMonth, expYear, name].filter((v): v is string => typeof v === "string"),
    fenceValues: [number, cvc].filter((v): v is string => typeof v === "string"),
  };
}

type SendCdp = NonNullable<PageLike["sendCdp"]>;

/**
 * The object the in-page function runs on: the target element for a ref, else the main-frame document. A ref that no
 * longer resolves refuses stale_generation: nothing was typed, so the host keeps a one-use secret ref.
 */
async function resolveAnchor(
  sendCdp: SendCdp,
  target: Target,
): Promise<{ readonly kind: "ok"; readonly objectId: string } | { readonly kind: "error"; readonly status: "stale_generation" | "unavailable" }> {
  try {
    const resolved = (
      target.kind === "ref"
        ? await sendCdp("DOM.resolveNode", { backendNodeId: target.backendNodeId })
        : await sendCdp("Runtime.evaluate", { expression: "document", returnByValue: false })
    ) as Record<string, unknown> | undefined;
    const holder = (target.kind === "ref" ? resolved?.["object"] : resolved?.["result"]) as { objectId?: unknown } | undefined;
    const objectId = holder?.objectId;
    if (typeof objectId !== "string" || objectId.length === 0) {
      return { kind: "error", status: target.kind === "ref" ? "stale_generation" : "unavailable" };
    }
    return { kind: "ok", objectId };
  } catch (err) {
    const msg = err instanceof Error ? err.message : String(err);
    if (target.kind === "ref" && /no node|could not find node|node with given id/i.test(msg)) {
      return { kind: "error", status: "stale_generation" };
    }
    return { kind: "error", status: "unavailable" };
  }
}

const KNOWN_STATUSES: ReadonlySet<string> = new Set(["ok", "origin_mismatch", "field_mismatch", "uncertain"]);

/** Calls the in-page function with the values as typed call arguments, bounded by the request's deadline. */
async function callFill(
  ctx: SecretFillContext,
  sendCdp: SendCdp,
  objectId: string,
  expectedOrigin: string,
  plan: FillPlan,
  target: Target,
): Promise<FillResult> {
  if (ctx.signal?.aborted || ctx.remainingMs() <= 0) return { status: "aborted_pre_effect" };
  const args = [expectedOrigin, plan.payload, target.kind, target.kind === "selector" ? target.selector : null, plan.kind];
  const call = sendCdp("Runtime.callFunctionOn", {
    objectId,
    functionDeclaration: plan.fn,
    arguments: args.map((value) => ({ value })),
    returnByValue: true,
  });
  let timer: ReturnType<typeof setTimeout> | undefined;
  let onAbort: (() => void) | undefined;
  const stopped = new Promise<"stopped">((resolve) => {
    timer = setTimeout(() => resolve("stopped"), Math.max(100, ctx.remainingMs()));
    onAbort = () => resolve("stopped");
    ctx.signal?.addEventListener("abort", onAbort, { once: true });
  });
  try {
    const raced = await Promise.race([call.then((reply) => ({ reply }) as const), stopped]);
    if (raced === "stopped") {
      call.catch(() => undefined);
      await sendCdp("Runtime.terminateExecution", {}).catch(() => undefined);
      return { status: "aborted_post_effect" };
    }
    const reply = raced.reply as Record<string, unknown> | undefined;
    const out = (reply?.["result"] as { value?: unknown } | undefined)?.value as Record<string, unknown> | undefined;
    const status = out?.["status"];
    if (reply?.["exceptionDetails"] !== undefined || typeof status !== "string" || !KNOWN_STATUSES.has(status)) {
      return { status: "uncertain" };
    }
    return {
      status: status as FillStatus,
      ...(typeof out?.["delivery"] === "string" ? { delivery: out["delivery"] } : {}),
      ...(Array.isArray(out?.["filledFields"])
        ? { filledFields: (out["filledFields"] as unknown[]).filter((f): f is string => typeof f === "string") }
        : {}),
    };
  } catch {
    return { status: ctx.signal?.aborted ? "aborted_post_effect" : "uncertain" };
  } finally {
    if (timer !== undefined) clearTimeout(timer);
    if (onAbort) ctx.signal?.removeEventListener("abort", onAbort);
  }
}

function finalize(op: "fill_secret" | "fill_login" | "fill_card", requestId: string, res: FillResult): ScreenTabOutcome {
  switch (res.status) {
    case "aborted_pre_effect":
      return refused("expired");
    case "aborted_post_effect":
    case "uncertain":
      return LOST;
    case "origin_mismatch":
    case "field_mismatch":
      return refused(res.status);
    case "ok": {
      if (op === "fill_secret") return dispatchedOk(requestId, { filled: true, delivery: "complete" });
      const delivery = res.delivery ?? "none";
      return dispatchedOk(requestId, {
        filled: delivery !== "none",
        delivery,
        ...(res.filledFields ? { filledFields: res.filledFields } : {}),
      });
    }
    default:
      return refused("unavailable");
  }
}

const NO_DOC: DocIdentity = { loaderId: null, historyEntryId: null };

export async function executeTabSecretFill(
  ctx: SecretFillContext,
  op: "fill_secret" | "fill_login" | "fill_card",
  request: Readonly<Record<string, unknown>>,
): Promise<ScreenTabOutcome> {
  const isExpired = (): boolean => ctx.signal?.aborted === true || ctx.remainingMs() <= 0;
  if (isExpired()) return refused("expired");
  const expectedOrigin = normalizeExpectedOrigin(request["origin"]);
  if (!expectedOrigin) return refused("params_not_allowed");
  const target = parseOptionalTarget(request["target"]);
  if (target === null) return refused("params_not_allowed");
  const plan = planFill(op, request);
  if (plan === null) return refused("params_not_allowed");
  if (!verifyLiveOrigin(ctx.page, expectedOrigin)) return refused("origin_mismatch");
  const sendCdp = ctx.page.sendCdp?.bind(ctx.page);
  // Without typed call arguments a value could only reach the page inside script text: refuse.
  if (!sendCdp) return refused("unsupported_op");

  return ctx.guards.withOriginGate(ctx.threadKey, expectedOrigin, async () => {
    if (isExpired()) return refused("expired");
    const pre = await readDocIdentity(ctx.page);
    if (isExpired()) return refused("expired");
    if (!verifyLiveOrigin(ctx.page, expectedOrigin)) return refused("origin_mismatch");
    if (ctx.guards.isEvaluateTainted(ctx.tabId, ctx.threadKey, expectedOrigin, pre.loaderId)) {
      return refused("redaction_refused");
    }
    if (!ctx.guards.recordSecretValues(ctx.threadKey, plan.maskValues, plan.fenceValues)) {
      return refused("redaction_history_lost");
    }
    const anchor = await resolveAnchor(sendCdp, target);
    if (anchor.kind !== "ok") return refused(anchor.status);
    let sent = false;
    let res: FillResult = { status: "uncertain" };
    try {
      if (isExpired()) return refused("expired");
      // The last check before the page is touched; the in-page function checks the frame origin once more.
      if (!verifyLiveOrigin(ctx.page, expectedOrigin)) return refused("origin_mismatch");
      ctx.guards.activateSecretFence(ctx.tabId, expectedOrigin, pre.loaderId);
      sent = true;
      res = await callFill(ctx, sendCdp, anchor.objectId, expectedOrigin, plan, target);
      return finalize(op, ctx.requestId, res);
    } finally {
      if (sent) {
        const post = await readDocIdentity(ctx.page).catch(() => NO_DOC);
        const clean = res.status === "ok" || res.status === "field_mismatch" || res.status === "origin_mismatch";
        ctx.guards.recordFillFence(ctx.tabId, expectedOrigin, pre, post, !clean);
      }
      await sendCdp("Runtime.releaseObject", { objectId: anchor.objectId }).catch(() => undefined);
    }
  });
}
