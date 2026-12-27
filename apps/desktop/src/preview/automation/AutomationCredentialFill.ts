// Secret, login and card fills for AutomationDomHelpers.ts. Every fill is bound to an origin. The element is resolved
// first, its document's origin is proved in an isolated world, where the page's own JavaScript cannot answer for it, and
// the fill runs on that same object: a navigation in between destroys the object, so the fill fails instead of reaching
// the next page. Nothing is typed when the proof is missing.
import type { DomFillOutcome, LiveSession, SessionLookup } from "./AutomationDomHelpers.ts";
import { readTopFrameId } from "./ClickTargetProbe.ts";
import { OWNER_REALM_VALUE_SOURCE } from "./OwnerRealmValue.ts";

const FILL_ORIGIN_WORLD_NAME = "goat2-fill-origin";

/** The focused element, inside open shadow roots too. */
const deepActiveElement = (fallback: string): string =>
  `(() => { let el = document.activeElement; while (el && el.shadowRoot && el.shadowRoot.activeElement) el = el.shadowRoot.activeElement; return el${fallback}; })()`;

/** Field lookup shared by the fill scripts; it reads open shadow roots and never crosses into another document. */
const FIELD_LOOKUP_SOURCE = `
  const goatIsInput = (el) => Boolean(el) && (el.tagName || "").toUpperCase() === "INPUT" && !el.disabled && !el.readOnly;
  const goatInputsUnder = (root) => {
    const found = [];
    let budget = 50000;
    const walk = (node, depth) => {
      if (node.shadowRoot && depth < 32) walk(node.shadowRoot, depth + 1);
      const all = typeof node.querySelectorAll === "function" ? node.querySelectorAll("*") : [];
      for (const el of all) {
        budget -= 1;
        if (budget < 0) return;
        if ((el.tagName || "").toUpperCase() === "INPUT") found.push(el);
        if (el.shadowRoot && depth < 32) walk(el.shadowRoot, depth + 1);
      }
    };
    walk(root, 0);
    return found;
  };
  // A custom element that wraps exactly one usable input stands for that input.
  const goatInnerInput = (el, accept) => {
    if (!el || !el.shadowRoot || (el.tagName || "").toUpperCase() === "INPUT") return el;
    const inner = goatInputsUnder(el).filter(accept);
    return inner.length === 1 ? inner[0] : el;
  };
  // The nearest form around the element, looking out through shadow hosts, or its whole document.
  const goatFieldScope = (el) => {
    for (let at = el, hops = 0; at && hops < 32; hops += 1) {
      const form = typeof at.closest === "function" ? at.closest("form") : null;
      if (form) return form;
      const root = typeof at.getRootNode === "function" ? at.getRootNode() : null;
      at = root && root.host ? root.host : null;
    }
    return (el && el.ownerDocument) || document;
  };
  // Whether a person can see the field. A page that asks for the password on its next step often keeps that field here.
  const goatShown = (el) => {
    if (typeof el.getBoundingClientRect !== "function") return true;
    if (typeof el.closest === "function" && el.closest("[aria-hidden='true'],[inert]")) return false;
    if (typeof el.checkVisibility === "function" && !el.checkVisibility({ opacityProperty: true })) return false;
    const view = el.ownerDocument && el.ownerDocument.defaultView;
    const style = view && typeof view.getComputedStyle === "function" ? view.getComputedStyle(el) : null;
    if (style && (style.display === "none" || style.visibility === "hidden" || style.visibility === "collapse")) return false;
    const box = el.getBoundingClientRect();
    if (box.width < 2 || box.height < 2) return false;
    return !view || (box.right + (view.scrollX || 0) > 0 && box.bottom + (view.scrollY || 0) > 0);
  };
  const goatOriginOf = (el) => {
    const view = el && el.ownerDocument && el.ownerDocument.defaultView;
    return view && view.location ? view.location.origin : window.location.origin;
  };
  const goatFill = (el, value) => {
    if (typeof el.focus === "function") el.focus();
    goatCommitValue(el, value);
  };
`;

const FILL_SECRET_SCRIPT = `function(secretVal, boundOrigin, fillKind) {${OWNER_REALM_VALUE_SOURCE}${FIELD_LOOKUP_SOURCE}
  if (!this || this.nodeType !== 1) return "mismatch";
  const docOrigin = goatOriginOf(this);
  if (!docOrigin || docOrigin === "null" || docOrigin !== boundOrigin) return "origin_mismatch";
  const accepts = (el) => {
    if (!goatIsInput(el)) return false;
    const type = (el.type || "text").toLowerCase();
    if (fillKind !== "one_time_code") return type === "password";
    const ac = (el.getAttribute("autocomplete") || "").toLowerCase();
    const im = (el.getAttribute("inputmode") || el.inputMode || "").toLowerCase();
    const meta = [el.name || "", el.id || "", el.placeholder || "", el.getAttribute("aria-label") || ""].join(" ");
    const maxLen = typeof el.maxLength === "number" ? el.maxLength : -1;
    return (
      type === "password" ||
      type === "tel" ||
      type === "number" ||
      ac === "one-time-code" ||
      im === "numeric" ||
      (type === "text" && (/otp|code|2fa|mfa|totp|pin|token|verif/i.test(meta) || (maxLen > 0 && maxLen <= 10)))
    );
  };
  const el = goatInnerInput(this, accepts);
  if (!accepts(el)) return "mismatch";
  goatFill(el, secretVal);
  return "ok";
}`;

const FILL_LOGIN_SCRIPT = `function(username, password, boundOrigin, hasTarget) {${OWNER_REALM_VALUE_SOURCE}${FIELD_LOOKUP_SOURCE}
  const docOrigin = goatOriginOf(this);
  if (!docOrigin || docOrigin === "null" || docOrigin !== boundOrigin) return "origin_mismatch";
  const nonUserTypes = new Set(["password", "hidden", "submit", "button", "checkbox", "radio", "file", "reset", "image"]);
  const isPass = (el) => goatIsInput(el) && (el.type || "").toLowerCase() === "password";
  const isUser = (el) => goatIsInput(el) && !nonUserTypes.has((el.type || "text").toLowerCase());
  const self = goatInnerInput(this, (el) => isPass(el) || isUser(el));
  // A sign-in component that holds its own fields is filled inside that component.
  const holdsFields = hasTarget && self === this && Boolean(self && self.shadowRoot) && goatInputsUnder(self).some(isPass);
  if (hasTarget && self && self.nodeType === 1) {
    if ((self.tagName || "").toUpperCase() === "TEXTAREA" || self.isContentEditable) return "field_mismatch";
    if (password !== null && username === null && !isPass(self) && !holdsFields) return "field_mismatch";
  }
  const inputs = goatInputsUnder(holdsFields ? self : goatFieldScope(self)).filter(goatIsInput);
  let passEl = isPass(self) ? self : (inputs.find(isPass) || null);
  if (password !== null && !passEl && username === null) return "field_mismatch";
  const userMeta = (i) => ((i.getAttribute("autocomplete") || "") + " " + (i.name || "") + " " + (i.id || "") + " " + (i.placeholder || "")).toLowerCase();
  let userEl = isUser(self) ? self : null;
  if (!userEl) {
    userEl = inputs.find((i) => isUser(i) && (
      (i.type || "").toLowerCase() === "email" ||
      /\\b(username|email|login|user|account|identifier)\\b/.test(userMeta(i))
    )) || null;
  }
  if (!userEl && passEl) {
    for (let idx = inputs.indexOf(passEl) - 1; idx >= 0; idx -= 1) {
      if (isUser(inputs[idx])) { userEl = inputs[idx]; break; }
    }
  }
  // Next to a username field in view, only a password field in view is this step's.
  if (username !== null && userEl && passEl && passEl !== self && !goatShown(passEl) && goatShown(userEl)) {
    passEl = inputs.find((i) => isPass(i) && goatShown(i)) || null;
  }
  const filled = [];
  const wantedCount = (username !== null ? 1 : 0) + (password !== null ? 1 : 0);
  if (username !== null && userEl) { goatFill(userEl, username); filled.push("username"); }
  if (password !== null && passEl) { goatFill(passEl, password); filled.push("password"); }
  const delivery = filled.length === 0 ? "none" : filled.length >= wantedCount ? "complete" : "partial";
  return { delivery, filledFields: filled };
}`;

const FILL_CARD_SCRIPT = `function(num, expMonth, expYear, cvc, name, boundOrigin, hasTarget) {${OWNER_REALM_VALUE_SOURCE}${FIELD_LOOKUP_SOURCE}
  const docOrigin = goatOriginOf(this);
  if (!docOrigin || docOrigin === "null" || docOrigin !== boundOrigin) return "origin_mismatch";
  const nonFillTypes = new Set(["hidden", "submit", "button", "checkbox", "radio", "file", "reset", "image"]);
  const isFillable = (el) => goatIsInput(el) && el.nodeType === 1 && !nonFillTypes.has((el.type || "text").toLowerCase());
  const self = goatInnerInput(this, isFillable);
  if (hasTarget && self && self.nodeType === 1) {
    if ((self.tagName || "").toUpperCase() === "TEXTAREA" || self.isContentEditable) return "field_mismatch";
  }
  const holdsFields = hasTarget && self === this && Boolean(self && self.shadowRoot) && goatInputsUnder(self).some(isFillable);
  const controls = goatInputsUnder(holdsFields ? self : goatFieldScope(self)).filter(isFillable);
  const explicitInput = hasTarget && isFillable(self) ? self : null;
  const hasAc = (el, tok) => (el.getAttribute("autocomplete") || "").toLowerCase().trim().split(/\\s+/).includes(tok);
  const meta = (el) => [el.getAttribute("autocomplete") || "", el.name || "", el.id || "", el.placeholder || "", el.getAttribute("aria-label") || ""].join(" ").toLowerCase();
  const used = new Set();
  const wanted = [num, expMonth, expYear, cvc, name].filter((v) => v !== null).length;
  const findField = (ac, regex) => {
    if (explicitInput && !used.has(explicitInput) && (hasAc(explicitInput, ac) || regex.test(meta(explicitInput)) || wanted === 1)) {
      used.add(explicitInput);
      return explicitInput;
    }
    const found = controls.find((el) => !used.has(el) && hasAc(el, ac)) || controls.find((el) => !used.has(el) && regex.test(meta(el))) || null;
    if (found) used.add(found);
    return found;
  };
  const filled = [];
  if (num !== null) {
    const el = findField("cc-number", /card.?num|cc.?num|cardnumber|\\bpan\\b/);
    if (el) { goatFill(el, num); filled.push("number"); }
  }
  const monthEl = expMonth !== null ? findField("cc-exp-month", /exp.?month|cc.?month|\\bmonth\\b/) : null;
  const yearEl = expYear !== null ? findField("cc-exp-year", /exp.?year|cc.?year|\\byear\\b/) : null;
  if (monthEl) { goatFill(monthEl, expMonth); filled.push("expMonth"); }
  if (yearEl) { goatFill(yearEl, expYear); filled.push("expYear"); }
  if (!monthEl && !yearEl && (expMonth !== null || expYear !== null)) {
    const expEl = findField("cc-exp", /cc.?exp|expir|mm\\s*\\/\\s*yy/);
    const mm = (expMonth || "").padStart(2, "0");
    const yy = (expYear || "").slice(-2);
    if (expEl) {
      goatFill(expEl, mm && yy ? mm + "/" + yy : (mm || yy));
      if (expMonth !== null) filled.push("expMonth");
      if (expYear !== null) filled.push("expYear");
    }
  }
  if (cvc !== null) {
    const el = findField("cc-csc", /cvc|cvv|csc|security.?code/);
    if (el) { goatFill(el, cvc); filled.push("cvc"); }
  }
  if (name !== null) {
    const el = findField("cc-name", /card.?name|cardholder|name.?on.?card/);
    if (el) { goatFill(el, name); filled.push("name"); }
  }
  const delivery = filled.length === 0 ? "none" : filled.length >= wanted ? "complete" : "partial";
  return { delivery, filledFields: filled };
}`;

async function release(session: LiveSession, objectId: string | null): Promise<void> {
  if (objectId) await session.send("Runtime.releaseObject", { objectId }).catch(() => undefined);
}

/**
 * Whether the object's document is the frame's own and has the expected origin, read where page scripts cannot
 * interfere. self.origin is the document's real origin: location.origin still names the site inside a sandboxed frame.
 */
async function hasProvenOrigin(session: LiveSession, frameId: string, targetObjectId: string, expectedOrigin: string): Promise<boolean> {
  let objectId: string | null = null;
  try {
    const described = (await session.send("DOM.describeNode", { objectId: targetObjectId })) as { readonly node?: { readonly backendNodeId?: unknown } };
    const backendNodeId = described?.node?.backendNodeId;
    if (typeof backendNodeId !== "number") return false;
    const world = (await session.send("Page.createIsolatedWorld", { frameId, worldName: FILL_ORIGIN_WORLD_NAME })) as { readonly executionContextId?: unknown };
    if (typeof world?.executionContextId !== "number") return false;
    const resolved = (await session.send("DOM.resolveNode", { backendNodeId, executionContextId: world.executionContextId })) as { readonly object?: { readonly objectId?: string } };
    objectId = resolved?.object?.objectId ?? null;
    if (!objectId) return false;
    const read = (await session.send("Runtime.callFunctionOn", {
      objectId,
      functionDeclaration: "function() { const view = this.ownerDocument && this.ownerDocument.defaultView; return view && view.location.origin === view.origin ? view.origin : null; }",
      returnByValue: true,
    })) as { readonly exceptionDetails?: unknown; readonly result?: { readonly value?: unknown } };
    const origin = read?.exceptionDetails === undefined ? read?.result?.value : null;
    return typeof origin === "string" && origin !== "null" && origin === expectedOrigin;
  } catch {
    return false;
  } finally {
    await release(session, objectId);
  }
}

/**
 * target_gone: the element or its frame no longer answers, nothing was typed. unknown_after_effect: the fill started and
 * its outcome is not known (a page hook threw, or the page or its frame went away on the input), so it may be typed.
 */
export type FillRefusal = "field_mismatch" | "origin_mismatch" | "target_gone" | "unknown_after_effect" | "devtools_open" | "unavailable" | null;

function parseFillOutcome(raw: unknown): DomFillOutcome | "field_mismatch" | "origin_mismatch" {
  if (raw === "origin_mismatch" || raw === "field_mismatch") return raw;
  const value = raw as { readonly delivery?: unknown; readonly filledFields?: unknown } | null | undefined;
  const delivery = value?.delivery === "complete" || value?.delivery === "partial" ? value.delivery : "none";
  const filledFields = Array.isArray(value?.filledFields) ? value.filledFields.filter((f): f is string => typeof f === "string") : [];
  return { delivery, filledFields };
}

export function createCredentialFillHelpers(sessionFor: SessionLookup) {
  /** The session and frame of the target's document, or why nothing may be typed there. */
  const targetOf = async (
    tabId: string,
    backendNodeId: number | undefined,
    frameId: string | undefined,
  ): Promise<{ readonly session: LiveSession; readonly frameId: string } | FillRefusal> => {
    const top = await sessionFor(tabId);
    if (top === null || typeof top === "string") return top;
    const topFrameId = await readTopFrameId((method, params) => top.send(method, params)).catch(() => null);
    // Observed main-frame refs carry the top frame's id.
    if (frameId === undefined || frameId === topFrameId) return topFrameId === null ? "origin_mismatch" : { session: top, frameId: topFrameId };
    // A frame alone names no field, and the focused element is looked up in the top document only.
    if (backendNodeId === undefined) return "field_mismatch";
    const session = await sessionFor(tabId, frameId);
    return session === null || typeof session === "string" ? session : { session, frameId };
  };

  /** Runs a fill script on the target, or on the focused element (inside open shadow roots) when there is no target. */
  const runFill = async (
    input: { readonly tabId: string; readonly backendNodeId: number | undefined; readonly origin: string; readonly frameId: string | undefined },
    script: string,
    args: ReadonlyArray<string | boolean | null>,
    focusedFallback: string,
  ): Promise<{ readonly value: unknown } | "no_element" | FillRefusal> => {
    const target = await targetOf(input.tabId, input.backendNodeId, input.frameId);
    if (target === null || typeof target === "string") return target;
    const found = target.session;
    let objectId: string | null = null;
    let started = false;
    try {
      if (input.backendNodeId !== undefined) {
        const resolved = (await found.send("DOM.resolveNode", { backendNodeId: input.backendNodeId })) as { readonly object?: { readonly objectId?: string } };
        objectId = resolved.object?.objectId ?? null;
      } else {
        const focused = (await found.send("Runtime.evaluate", { expression: deepActiveElement(focusedFallback), returnByValue: false })) as { readonly result?: { readonly objectId?: string } };
        objectId = focused.result?.objectId ?? null;
      }
      if (!objectId) return "no_element";
      if (!(await hasProvenOrigin(found, target.frameId, objectId, input.origin))) return "origin_mismatch";
      started = true;
      const response = (await found.send("Runtime.callFunctionOn", {
        objectId,
        functionDeclaration: script,
        arguments: args.map((value) => ({ value })),
        returnByValue: true,
      })) as { readonly exceptionDetails?: unknown; readonly result?: { readonly value?: unknown } };
      // The script can throw after a value was written (a page hook on the field): never report that as nothing typed.
      if (response.exceptionDetails !== undefined) return "unknown_after_effect";
      return { value: response.result?.value };
    } catch {
      if (started) return "unknown_after_effect";
      if (found.isDestroyed()) return null;
      return found.isDevToolsOpened() ? "devtools_open" : "target_gone";
    } finally {
      await release(found, objectId);
    }
  };

  return {
    async fillSecretField(
      tabId: string,
      backendNodeId: number | undefined,
      value: string,
      expectedOrigin: string,
      kind: "secret" | "one_time_code" = "secret",
      frameId?: string,
    ): Promise<"ok" | FillRefusal> {
      const ran = await runFill({ tabId, backendNodeId, origin: expectedOrigin, frameId }, FILL_SECRET_SCRIPT, [value, expectedOrigin, kind], "");
      if (ran === "no_element") return "field_mismatch";
      if (ran === null || typeof ran === "string") return ran;
      return ran.value === "ok" || ran.value === "origin_mismatch" ? ran.value : "field_mismatch";
    },

    async fillLoginFields(
      tabId: string,
      backendNodeId: number | undefined,
      credentials: { readonly username?: string; readonly password?: string },
      expectedOrigin: string,
      frameId?: string,
    ): Promise<DomFillOutcome | FillRefusal> {
      const args = [credentials.username ?? null, credentials.password ?? null, expectedOrigin, backendNodeId !== undefined];
      const ran = await runFill({ tabId, backendNodeId, origin: expectedOrigin, frameId }, FILL_LOGIN_SCRIPT, args, " || document.body");
      if (ran === "no_element") return { delivery: "none", filledFields: [] };
      return ran === null || typeof ran === "string" ? ran : parseFillOutcome(ran.value);
    },

    async fillCardFields(
      tabId: string,
      backendNodeId: number | undefined,
      card: { readonly number?: string; readonly expMonth?: string; readonly expYear?: string; readonly cvc?: string; readonly name?: string },
      expectedOrigin: string,
      frameId?: string,
    ): Promise<DomFillOutcome | FillRefusal> {
      const args = [card.number ?? null, card.expMonth ?? null, card.expYear ?? null, card.cvc ?? null, card.name ?? null, expectedOrigin, backendNodeId !== undefined];
      const ran = await runFill({ tabId, backendNodeId, origin: expectedOrigin, frameId }, FILL_CARD_SCRIPT, args, " || document.body");
      if (ran === "no_element") return { delivery: "none", filledFields: [] };
      return ran === null || typeof ran === "string" ? ran : parseFillOutcome(ran.value);
    },
  };
}
