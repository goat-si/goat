// Host-only secret, login, and payment-card fill actions for @goat2/browser-helper (FA-P0-1).
// Enforces live origin binding, pre-fill evaluate taint refusal, thread secret registration into
// DynamicSecretRedactor, and post-fill document fencing before any value touches the DOM.
import { parseTarget, type ScreenTabOutcome } from "./observation.ts";
import type { PageLike } from "./pageAdapter.ts";
import { originOfUrl, readMainFrameLoaderId, type TabGuardStore } from "./tabGuards.ts";

export interface SecretFillContext {
  readonly tabId: string;
  readonly threadKey: string;
  readonly page: PageLike;
  readonly guards: TabGuardStore;
  readonly requestId: string;
  readonly remainingMs: () => number;
  readonly signal?: AbortSignal;
  readonly resolveSelectorBackendId?: (selector: string) => Promise<number | null>;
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

function normalizeExpectedOrigin(raw: unknown): string | null {
  if (typeof raw !== "string" || raw.length === 0) return null;
  return originOfUrl(raw);
}

function verifyLiveOrigin(page: PageLike, expectedOrigin: string): boolean {
  const actual = originOfUrl(page.url());
  return actual !== null && actual === expectedOrigin;
}

/**
 * Safe isolated DOM value setter (native HTMLInputElement/HTMLTextAreaElement setter + input/change events).
 * Always re-verifies window.location.origin inside the document before mutating any field.
 */
function buildSingleSecretFillExpression(
  expectedOrigin: string,
  value: string,
  kind: "secret" | "one_time_code",
  selector: string | undefined,
): string {
  return `((expectedOrigin, value, kind, selector) => {
    if (window.location.origin !== expectedOrigin) return { status: "origin_mismatch" };
    const setVal = (el, val) => {
      const proto = el.tagName === "TEXTAREA" ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
      const desc = Object.getOwnPropertyDescriptor(proto, "value");
      if (desc && typeof desc.set === "function") desc.set.call(el, val);
      else el.value = val;
      el.focus();
      el.dispatchEvent(new Event("input", { bubbles: true }));
      el.dispatchEvent(new Event("change", { bubbles: true }));
    };
    const isUsable = (el) =>
      el && (el.tagName === "INPUT" || el.tagName === "TEXTAREA") && !el.disabled && !el.readOnly;
    let target = selector ? document.querySelector(selector) : null;
    if (!target && !selector) {
      const active = document.activeElement;
      if (isUsable(active)) target = active;
      else if (kind === "one_time_code") {
        target = document.querySelector('input[autocomplete="one-time-code"], input[name*="otp" i], input[name*="code" i], input[type="tel"], input[type="text"]');
      } else {
        target = document.querySelector('input[type="password"], input[autocomplete*="password" i], input[type="text"], textarea');
      }
    }
    if (!isUsable(target)) return { status: "field_mismatch" };
    setVal(target, value);
    return { status: "ok" };
  })(${JSON.stringify(expectedOrigin)}, ${JSON.stringify(value)}, ${JSON.stringify(kind)}, ${JSON.stringify(selector ?? null)})`;
}

function buildLoginFillExpression(
  expectedOrigin: string,
  credentials: { readonly username?: string; readonly password?: string },
  selector: string | undefined,
): string {
  return `((expectedOrigin, creds, selector) => {
    if (window.location.origin !== expectedOrigin) return { status: "origin_mismatch" };
    const setVal = (el, val) => {
      const desc = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value");
      if (desc && typeof desc.set === "function") desc.set.call(el, val);
      else el.value = val;
      el.focus();
      el.dispatchEvent(new Event("input", { bubbles: true }));
      el.dispatchEvent(new Event("change", { bubbles: true }));
    };
    const isUsable = (el) => el && el.tagName === "INPUT" && !el.disabled && !el.readOnly;
    const anchor = selector ? document.querySelector(selector) : null;
    if (selector && !anchor) return { status: "field_mismatch" };
    const scope = anchor ? (anchor.closest("form") ?? anchor) : document;
    const queryWithin = (sel) => {
      if (anchor && scope === anchor && typeof anchor.matches === "function" && anchor.matches(sel)) return anchor;
      return typeof scope.querySelector === "function" ? scope.querySelector(sel) : null;
    };
    const userSel = 'input[autocomplete="username"], input[type="email"], input[name*="user" i], input[name*="email" i], input[name*="login" i], input[type="text"]';
    const passSel = 'input[type="password"], input[autocomplete="current-password"]';
    const filledFields = [];
    if (creds.username) {
      const u = (isUsable(anchor) && anchor.type !== "password" && anchor.matches(userSel) ? anchor : null) || queryWithin(userSel);
      if (isUsable(u)) { setVal(u, creds.username); filledFields.push("username"); }
    }
    if (creds.password) {
      const p = (isUsable(anchor) && anchor.matches(passSel) ? anchor : null) || queryWithin(passSel);
      if (isUsable(p)) { setVal(p, creds.password); filledFields.push("password"); }
    }
    if (filledFields.length === 0) return { status: "field_mismatch" };
    const wanted = (creds.username ? 1 : 0) + (creds.password ? 1 : 0);
    return { status: "ok", delivery: filledFields.length >= wanted ? "complete" : "partial", filledFields };
  })(${JSON.stringify(expectedOrigin)}, ${JSON.stringify(credentials)}, ${JSON.stringify(selector ?? null)})`;
}

function buildCardFillExpression(
  expectedOrigin: string,
  card: {
    readonly number?: string;
    readonly expMonth?: string;
    readonly expYear?: string;
    readonly cvc?: string;
    readonly name?: string;
  },
  selector: string | undefined,
): string {
  return `((expectedOrigin, card, selector) => {
    if (window.location.origin !== expectedOrigin) return { status: "origin_mismatch" };
    const setVal = (el, val) => {
      const desc = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value");
      if (desc && typeof desc.set === "function") desc.set.call(el, val);
      else el.value = val;
      el.focus();
      el.dispatchEvent(new Event("input", { bubbles: true }));
      el.dispatchEvent(new Event("change", { bubbles: true }));
    };
    const isUsable = (el) => el && el.tagName === "INPUT" && !el.disabled && !el.readOnly;
    const anchor = selector ? document.querySelector(selector) : null;
    if (selector && !anchor) return { status: "field_mismatch" };
    const scope = anchor ? (anchor.closest("form") ?? anchor) : document;
    const queryWithin = (sel) => {
      if (anchor && scope === anchor && typeof anchor.matches === "function" && anchor.matches(sel)) return anchor;
      return typeof scope.querySelector === "function" ? scope.querySelector(sel) : null;
    };
    const map = [
      ["number", card.number, 'input[autocomplete="cc-number"], input[name*="card" i][name*="num" i], input[name*="cc-number" i]'],
      ["expiryMonth", card.expMonth, 'input[autocomplete="cc-exp-month"], input[name*="exp" i][name*="month" i]'],
      ["expiryYear", card.expYear, 'input[autocomplete="cc-exp-year"], input[name*="exp" i][name*="year" i]'],
      ["cvc", card.cvc, 'input[autocomplete="cc-csc"], input[name*="cvc" i], input[name*="cvv" i], input[name*="csc" i]'],
      ["name", card.name, 'input[autocomplete="cc-name"], input[name*="card" i][name*="name" i]'],
    ];
    const filledFields = [];
    let wanted = 0;
    for (const [key, val, sel] of map) {
      if (!val) continue;
      wanted += 1;
      const el = (isUsable(anchor) && anchor.matches(sel) ? anchor : null) || queryWithin(sel);
      if (isUsable(el)) { setVal(el, val); filledFields.push(key); }
    }
    if (filledFields.length === 0) return { status: "field_mismatch" };
    return { status: "ok", delivery: filledFields.length >= wanted ? "complete" : "partial", filledFields };
  })(${JSON.stringify(expectedOrigin)}, ${JSON.stringify(card)}, ${JSON.stringify(selector ?? null)})`;
}

interface StructuredFillResult {
  readonly status?: string;
  readonly delivery?: string;
  readonly filledFields?: string[];
}

const LOGIN_BACKEND_NODE_FILL_FN = `function(expectedOrigin, creds) {
  if (window.location.origin !== expectedOrigin) return { status: "origin_mismatch" };
  if (!this || this.nodeType !== 1 || !this.isConnected) return { status: "field_mismatch" };
  const setVal = (el, val) => {
    const desc = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value");
    if (desc && typeof desc.set === "function") desc.set.call(el, val);
    else el.value = val;
    el.focus();
    el.dispatchEvent(new Event("input", { bubbles: true }));
    el.dispatchEvent(new Event("change", { bubbles: true }));
  };
  const isUsable = (el) => el && el.tagName === "INPUT" && !el.disabled && !el.readOnly;
  const scope = (typeof this.closest === "function" ? this.closest("form") : null) || this;
  const queryWithin = (sel) => {
    if (scope === this && typeof this.matches === "function" && this.matches(sel)) return this;
    return typeof scope.querySelector === "function" ? scope.querySelector(sel) : null;
  };
  const userSel = 'input[autocomplete="username"], input[type="email"], input[name*="user" i], input[name*="email" i], input[name*="login" i], input[type="text"]';
  const passSel = 'input[type="password"], input[autocomplete="current-password"]';
  const filledFields = [];
  if (creds.username) {
    const u = (isUsable(this) && this.type !== "password" && this.matches(userSel) ? this : null) || queryWithin(userSel);
    if (isUsable(u)) { setVal(u, creds.username); filledFields.push("username"); }
  }
  if (creds.password) {
    const p = (isUsable(this) && this.matches(passSel) ? this : null) || queryWithin(passSel);
    if (isUsable(p)) { setVal(p, creds.password); filledFields.push("password"); }
  }
  if (filledFields.length === 0) return { status: "field_mismatch" };
  const wanted = (creds.username ? 1 : 0) + (creds.password ? 1 : 0);
  return { status: "ok", delivery: filledFields.length >= wanted ? "complete" : "partial", filledFields };
}`;

const CARD_BACKEND_NODE_FILL_FN = `function(expectedOrigin, card) {
  if (window.location.origin !== expectedOrigin) return { status: "origin_mismatch" };
  if (!this || this.nodeType !== 1 || !this.isConnected) return { status: "field_mismatch" };
  const setVal = (el, val) => {
    const desc = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value");
    if (desc && typeof desc.set === "function") desc.set.call(el, val);
    else el.value = val;
    el.focus();
    el.dispatchEvent(new Event("input", { bubbles: true }));
    el.dispatchEvent(new Event("change", { bubbles: true }));
  };
  const isUsable = (el) => el && el.tagName === "INPUT" && !el.disabled && !el.readOnly;
  const scope = (typeof this.closest === "function" ? this.closest("form") : null) || this;
  const queryWithin = (sel) => {
    if (scope === this && typeof this.matches === "function" && this.matches(sel)) return this;
    return typeof scope.querySelector === "function" ? scope.querySelector(sel) : null;
  };
  const map = [
    ["number", card.number, 'input[autocomplete="cc-number"], input[name*="card" i][name*="num" i], input[name*="cc-number" i]'],
    ["expiryMonth", card.expMonth, 'input[autocomplete="cc-exp-month"], input[name*="exp" i][name*="month" i]'],
    ["expiryYear", card.expYear, 'input[autocomplete="cc-exp-year"], input[name*="exp" i][name*="year" i]'],
    ["cvc", card.cvc, 'input[autocomplete="cc-csc"], input[name*="cvc" i], input[name*="cvv" i], input[name*="csc" i]'],
    ["name", card.name, 'input[autocomplete="cc-name"], input[name*="card" i][name*="name" i]'],
  ];
  const filledFields = [];
  let wanted = 0;
  for (const [key, val, sel] of map) {
    if (!val) continue;
    wanted += 1;
    const el = (isUsable(this) && this.matches(sel) ? this : null) || queryWithin(sel);
    if (isUsable(el)) { setVal(el, val); filledFields.push(key); }
  }
  if (filledFields.length === 0) return { status: "field_mismatch" };
  return { status: "ok", delivery: filledFields.length >= wanted ? "complete" : "partial", filledFields };
}`;

async function resolveBackendNodeObjectId(
  ctx: SecretFillContext,
  backendNodeId: number,
): Promise<
  | { readonly kind: "ok"; readonly objectId: string }
  | { readonly kind: "error"; readonly status: "field_mismatch" | "unavailable" }
> {
  if (!ctx.page.sendCdp) return { kind: "error", status: "unavailable" };
  try {
    const resolved = (await ctx.page.sendCdp("DOM.resolveNode", { backendNodeId })) as Record<string, unknown> | undefined;
    const objectId = (resolved?.["object"] as { objectId?: string } | undefined)?.objectId;
    if (!objectId) return { kind: "error", status: "field_mismatch" };
    return { kind: "ok", objectId };
  } catch (err) {
    const msg = err instanceof Error ? err.message : String(err);
    if (/no node|could not find node|node with given id/i.test(msg)) {
      return { kind: "error", status: "field_mismatch" };
    }
    return { kind: "error", status: "unavailable" };
  }
}

async function callStructuredBackendNodeFill(
  ctx: SecretFillContext,
  backendNodeId: number,
  expectedOrigin: string,
  payload: Record<string, unknown>,
  functionDeclaration: string,
): Promise<StructuredFillResult> {
  if (!ctx.page.sendCdp) return { status: "unavailable" };
  if (ctx.signal?.aborted) return { status: "aborted_pre_effect" };
  const resolved = await resolveBackendNodeObjectId(ctx, backendNodeId);
  if (resolved.kind !== "ok") return { status: resolved.status };
  try {
    if (ctx.signal?.aborted) return { status: "aborted_pre_effect" };
    const call = (await ctx.page.sendCdp("Runtime.callFunctionOn", {
      objectId: resolved.objectId,
      arguments: [{ value: expectedOrigin }, { value: payload }],
      returnByValue: true,
      functionDeclaration,
    })) as Record<string, unknown> | undefined;
    const out = (call?.["result"] as { value?: unknown } | undefined)?.value;
    if (out && typeof out === "object") {
      return out as StructuredFillResult;
    }
    return { status: ctx.signal?.aborted ? "aborted_post_effect" : "unavailable" };
  } catch {
    return { status: ctx.signal?.aborted ? "aborted_post_effect" : "unavailable" };
  } finally {
    await ctx.page.sendCdp("Runtime.releaseObject", { objectId: resolved.objectId }).catch(() => undefined);
  }
}

/**
 * Activates the post-fill secret fence before attempting any DOM fill AND re-binds the fence
 * to the post-fill loaderId in a finally block so a mid-fill same-origin navigation (TOCTOU)
 * can never leave the newly filled document unfenced.
 */
async function withPostFillFenceRebind<T>(
  ctx: SecretFillContext,
  expectedOrigin: string,
  preLoaderId: string | null,
  runFill: () => Promise<T>,
): Promise<T> {
  ctx.guards.activateSecretFence(ctx.tabId, expectedOrigin, preLoaderId);
  try {
    return await runFill();
  } finally {
    const postLoaderId = await readMainFrameLoaderId(ctx.page).catch(() => null);
    ctx.guards.activateSecretFence(ctx.tabId, expectedOrigin, postLoaderId);
  }
}

function finalizeStructuredFillOutcome(requestId: string, res: StructuredFillResult | undefined): ScreenTabOutcome {
  if (res?.status === "aborted_pre_effect") {
    return refused("expired");
  }
  if (res?.status === "aborted_post_effect") {
    return { kind: "unknown", reason: "lost_channel" };
  }
  if (res?.status === "ok") {
    const delivery = res.delivery ?? "none";
    return dispatchedOk(requestId, {
      filled: delivery !== "none",
      delivery,
      ...(Array.isArray(res.filledFields) ? { filledFields: res.filledFields } : {}),
    });
  }
  return refused(res?.status === "origin_mismatch" || res?.status === "field_mismatch" ? res.status : "unavailable");
}

async function fillTargetBackendNode(
  ctx: SecretFillContext,
  backendNodeId: number,
  expectedOrigin: string,
  value: string,
): Promise<"ok" | "field_mismatch" | "origin_mismatch" | "unavailable" | "aborted_pre_effect" | "aborted_post_effect"> {
  if (!ctx.page.sendCdp) return "unavailable";
  if (ctx.signal?.aborted) return "aborted_pre_effect";
  const resolved = await resolveBackendNodeObjectId(ctx, backendNodeId);
  if (resolved.kind !== "ok") return resolved.status;
  try {
    if (ctx.signal?.aborted) return "aborted_pre_effect";
    const call = (await ctx.page.sendCdp("Runtime.callFunctionOn", {
      objectId: resolved.objectId,
      arguments: [{ value: expectedOrigin }, { value }],
      returnByValue: true,
      functionDeclaration: `function(expectedOrigin, val) {
        if (window.location.origin !== expectedOrigin) return "origin_mismatch";
        if (!this || (this.tagName !== "INPUT" && this.tagName !== "TEXTAREA") || this.disabled || this.readOnly) return "field_mismatch";
        const proto = this.tagName === "TEXTAREA" ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
        const desc = Object.getOwnPropertyDescriptor(proto, "value");
        if (desc && typeof desc.set === "function") desc.set.call(this, val);
        else this.value = val;
        this.focus();
        this.dispatchEvent(new Event("input", { bubbles: true }));
        this.dispatchEvent(new Event("change", { bubbles: true }));
        return "ok";
      }`,
    })) as Record<string, unknown> | undefined;
    const out = (call?.["result"] as { value?: unknown } | undefined)?.value;
    if (out === "ok" || out === "field_mismatch" || out === "origin_mismatch") return out;
    return ctx.signal?.aborted ? "aborted_post_effect" : "unavailable";
  } catch {
    return ctx.signal?.aborted ? "aborted_post_effect" : "unavailable";
  } finally {
    await ctx.page.sendCdp("Runtime.releaseObject", { objectId: resolved.objectId }).catch(() => undefined);
  }
}

function parseOptionalTarget(raw: unknown): { readonly kind: "none" } | { readonly kind: "ref"; readonly backendNodeId: number } | { readonly kind: "selector"; readonly selector: string } | null {
  if (raw === undefined) return { kind: "none" };
  const parsed = parseTarget(raw);
  if (!parsed || parsed.kind === "point") return null;
  if (parsed.kind === "ref") return { kind: "ref", backendNodeId: parsed.elementRef.backendNodeId };
  return { kind: "selector", selector: parsed.selector };
}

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
  if (!verifyLiveOrigin(ctx.page, expectedOrigin)) return refused("origin_mismatch");
  const currentLoaderId = await readMainFrameLoaderId(ctx.page);
  if (isExpired()) return refused("expired");
  if (ctx.guards.isEvaluateTainted(ctx.tabId, ctx.threadKey, expectedOrigin, currentLoaderId)) {
    return refused("redaction_refused");
  }

  if (op === "fill_secret") {
    const value = request["value"];
    const fillKind = request["kind"] ?? "secret";
    if (
      typeof value !== "string" ||
      value.length === 0 ||
      (fillKind !== "secret" && fillKind !== "one_time_code")
    ) {
      return refused("params_not_allowed");
    }
    if (isExpired()) return refused("expired");
    if (!ctx.guards.recordSecretValues(ctx.threadKey, [value])) return refused("redaction_history_lost");
    if (target.kind === "ref") {
      const status = await withPostFillFenceRebind(ctx, expectedOrigin, currentLoaderId, () =>
        fillTargetBackendNode(ctx, target.backendNodeId, expectedOrigin, value),
      );
      if (status === "aborted_pre_effect") return refused("expired");
      if (status === "aborted_post_effect") return { kind: "unknown", reason: "lost_channel" };
      return status === "ok" ? dispatchedOk(ctx.requestId, { filled: true, delivery: "complete" }) : refused(status);
    }
    const expr = buildSingleSecretFillExpression(expectedOrigin, value, fillKind, target.kind === "selector" ? target.selector : undefined);
    const evalRes = await withPostFillFenceRebind(ctx, expectedOrigin, currentLoaderId, () =>
      ctx.page.evaluateExpression(expr, Math.max(100, ctx.remainingMs()), ctx.signal),
    );
    if (!evalRes.ok) return { kind: "unknown", reason: "lost_channel" };
    const status = (evalRes.value as { status?: string } | undefined)?.status;
    if (status === "ok") return dispatchedOk(ctx.requestId, { filled: true, delivery: "complete" });
    return refused(status === "origin_mismatch" || status === "field_mismatch" ? status : "unavailable");
  }

  if (op === "fill_login") {
    const nested =
      typeof request["credentials"] === "object" && request["credentials"] !== null && !Array.isArray(request["credentials"])
        ? (request["credentials"] as Record<string, unknown>)
        : undefined;
    const username = optNonEmpty(request["username"] ?? nested?.["username"]);
    const password = optNonEmpty(request["password"] ?? nested?.["password"]);
    if (username === null || password === null || (!username && !password)) return refused("params_not_allowed");
    if (isExpired()) return refused("expired");
    const secretVals = [password, username].filter((v): v is string => typeof v === "string");
    if (!ctx.guards.recordSecretValues(ctx.threadKey, secretVals)) return refused("redaction_history_lost");
    const creds = {
      ...(username !== undefined ? { username } : {}),
      ...(password !== undefined ? { password } : {}),
    };
    if (target.kind === "ref") {
      const res = await withPostFillFenceRebind(ctx, expectedOrigin, currentLoaderId, () =>
        callStructuredBackendNodeFill(ctx, target.backendNodeId, expectedOrigin, creds, LOGIN_BACKEND_NODE_FILL_FN),
      );
      return finalizeStructuredFillOutcome(ctx.requestId, res);
    }
    const expr = buildLoginFillExpression(expectedOrigin, creds, target.kind === "selector" ? target.selector : undefined);
    const evalRes = await withPostFillFenceRebind(ctx, expectedOrigin, currentLoaderId, () =>
      ctx.page.evaluateExpression(expr, Math.max(100, ctx.remainingMs()), ctx.signal),
    );
    if (!evalRes.ok) return { kind: "unknown", reason: "lost_channel" };
    return finalizeStructuredFillOutcome(ctx.requestId, evalRes.value as StructuredFillResult | undefined);
  }

  // op === "fill_card"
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
    return refused("params_not_allowed");
  }
  if (isExpired()) return refused("expired");
  const secretVals = [number, cvc, expMonth, expYear, name].filter((v): v is string => typeof v === "string");
  if (!ctx.guards.recordSecretValues(ctx.threadKey, secretVals)) return refused("redaction_history_lost");
  const cardPayload = {
    ...(number !== undefined ? { number } : {}),
    ...(expMonth !== undefined ? { expMonth } : {}),
    ...(expYear !== undefined ? { expYear } : {}),
    ...(cvc !== undefined ? { cvc } : {}),
    ...(name !== undefined ? { name } : {}),
  };
  if (target.kind === "ref") {
    const res = await withPostFillFenceRebind(ctx, expectedOrigin, currentLoaderId, () =>
      callStructuredBackendNodeFill(ctx, target.backendNodeId, expectedOrigin, cardPayload, CARD_BACKEND_NODE_FILL_FN),
    );
    return finalizeStructuredFillOutcome(ctx.requestId, res);
  }
  const expr = buildCardFillExpression(expectedOrigin, cardPayload, target.kind === "selector" ? target.selector : undefined);
  const evalRes = await withPostFillFenceRebind(ctx, expectedOrigin, currentLoaderId, () =>
    ctx.page.evaluateExpression(expr, Math.max(100, ctx.remainingMs()), ctx.signal),
  );
  if (!evalRes.ok) return { kind: "unknown", reason: "lost_channel" };
  return finalizeStructuredFillOutcome(ctx.requestId, evalRes.value as StructuredFillResult | undefined);
}
