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
    const scope = selector ? (document.querySelector(selector)?.closest("form") ?? document) : document;
    const filledFields = [];
    if (creds.username) {
      const u = scope.querySelector('input[autocomplete="username"], input[type="email"], input[name*="user" i], input[name*="email" i], input[name*="login" i], input[type="text"]');
      if (isUsable(u)) { setVal(u, creds.username); filledFields.push("username"); }
    }
    if (creds.password) {
      const p = (selector ? document.querySelector(selector) : null) || scope.querySelector('input[type="password"], input[autocomplete="current-password"]');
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
    const scope = selector ? (document.querySelector(selector)?.closest("form") ?? document) : document;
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
      const el = scope.querySelector(sel);
      if (isUsable(el)) { setVal(el, val); filledFields.push(key); }
    }
    if (filledFields.length === 0) return { status: "field_mismatch" };
    return { status: "ok", delivery: filledFields.length >= wanted ? "complete" : "partial", filledFields };
  })(${JSON.stringify(expectedOrigin)}, ${JSON.stringify(card)}, ${JSON.stringify(selector ?? null)})`;
}

async function fillTargetBackendNode(
  ctx: SecretFillContext,
  backendNodeId: number,
  expectedOrigin: string,
  value: string,
): Promise<"ok" | "field_mismatch" | "origin_mismatch" | "unavailable"> {
  if (!ctx.page.sendCdp) return "unavailable";
  try {
    const resolved = (await ctx.page.sendCdp("DOM.resolveNode", { backendNodeId })) as Record<string, unknown> | undefined;
    const objectId = (resolved?.["object"] as { objectId?: string } | undefined)?.objectId;
    if (!objectId) return "field_mismatch";
    const call = (await ctx.page.sendCdp("Runtime.callFunctionOn", {
      objectId,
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
    return "unavailable";
  } catch {
    return "unavailable";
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
  const expectedOrigin = normalizeExpectedOrigin(request["origin"]);
  if (!expectedOrigin) return refused("params_not_allowed");
  const target = parseOptionalTarget(request["target"]);
  if (target === null) return refused("params_not_allowed");
  if (!verifyLiveOrigin(ctx.page, expectedOrigin)) return refused("origin_mismatch");
  const currentLoaderId = await readMainFrameLoaderId(ctx.page);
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
    if (!ctx.guards.recordSecretValues(ctx.threadKey, [value])) return refused("redaction_history_lost");
    ctx.guards.activateSecretFence(ctx.tabId, expectedOrigin, currentLoaderId);
    if (target.kind === "ref") {
      const status = await fillTargetBackendNode(ctx, target.backendNodeId, expectedOrigin, value);
      return status === "ok" ? dispatchedOk(ctx.requestId, { filled: true, delivery: "complete" }) : refused(status);
    }
    const expr = buildSingleSecretFillExpression(expectedOrigin, value, fillKind, target.kind === "selector" ? target.selector : undefined);
    const evalRes = await ctx.page.evaluateExpression(expr, Math.max(100, ctx.remainingMs()));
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
    const secretVals = [password, username].filter((v): v is string => typeof v === "string");
    if (!ctx.guards.recordSecretValues(ctx.threadKey, secretVals)) return refused("redaction_history_lost");
    ctx.guards.activateSecretFence(ctx.tabId, expectedOrigin, currentLoaderId);
    const expr = buildLoginFillExpression(
      expectedOrigin,
      { ...(username !== undefined ? { username } : {}), ...(password !== undefined ? { password } : {}) },
      target.kind === "selector" ? target.selector : undefined,
    );
    const evalRes = await ctx.page.evaluateExpression(expr, Math.max(100, ctx.remainingMs()));
    if (!evalRes.ok) return { kind: "unknown", reason: "lost_channel" };
    const res = evalRes.value as { status?: string; delivery?: string; filledFields?: string[] } | undefined;
    if (res?.status === "ok") {
      const delivery = res.delivery ?? "none";
      return dispatchedOk(ctx.requestId, {
        filled: delivery !== "none",
        delivery,
        ...(Array.isArray(res.filledFields) ? { filledFields: res.filledFields } : {}),
      });
    }
    return refused(res?.status === "origin_mismatch" || res?.status === "field_mismatch" ? res.status : "unavailable");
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
  const secretVals = [number, cvc, expMonth, expYear, name].filter((v): v is string => typeof v === "string");
  if (!ctx.guards.recordSecretValues(ctx.threadKey, secretVals)) return refused("redaction_history_lost");
  ctx.guards.activateSecretFence(ctx.tabId, expectedOrigin, currentLoaderId);
  const expr = buildCardFillExpression(
    expectedOrigin,
    {
      ...(number !== undefined ? { number } : {}),
      ...(expMonth !== undefined ? { expMonth } : {}),
      ...(expYear !== undefined ? { expYear } : {}),
      ...(cvc !== undefined ? { cvc } : {}),
      ...(name !== undefined ? { name } : {}),
    },
    target.kind === "selector" ? target.selector : undefined,
  );
  const evalRes = await ctx.page.evaluateExpression(expr, Math.max(100, ctx.remainingMs()));
  if (!evalRes.ok) return { kind: "unknown", reason: "lost_channel" };
  const res = evalRes.value as { status?: string; delivery?: string; filledFields?: string[] } | undefined;
  if (res?.status === "ok") {
    const delivery = res.delivery ?? "none";
    return dispatchedOk(ctx.requestId, {
      filled: delivery !== "none",
      delivery,
      ...(Array.isArray(res.filledFields) ? { filledFields: res.filledFields } : {}),
    });
  }
  return refused(res?.status === "origin_mismatch" || res?.status === "field_mismatch" ? res.status : "unavailable");
}
