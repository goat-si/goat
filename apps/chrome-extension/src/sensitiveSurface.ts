// Fail-closed classification for pages and fields where agent actions require a person.

import { BridgeOperationError, isRecord } from "./protocol.ts";

export type SensitivePageKind = "payment" | "oauth_consent";
export type SensitiveTargetKind =
  | "secret_input"
  | "one_time_code"
  | "payment_input"
  // Typing goes into a focused frame whose document this page cannot read (another origin).
  | "unverifiable_frame";

export interface SensitiveSurfaceProbe {
  readonly pageKind: SensitivePageKind | null;
  readonly targetKind: SensitiveTargetKind | null;
  readonly hasSecretInputs: boolean;
}

export function classifySensitivePageUrl(rawUrl: string | undefined): SensitivePageKind | null {
  if (rawUrl === undefined) return null;
  try {
    const url = new URL(rawUrl);
    const path = url.pathname.toLowerCase();
    if (/(?:^|\/)(?:checkout|payments?|pay)(?:\/|$)/u.test(path)) return "payment";
    const hasOAuthRequest = url.searchParams.has("client_id") && url.searchParams.has("response_type");
    const authorizationPath =
      /(?:oauth|oidc|authorize|consent)/u.test(path) && /(?:authorize|consent)/u.test(path);
    return hasOAuthRequest || authorizationPath ? "oauth_consent" : null;
  } catch {
    return null;
  }
}

export function isSensitiveSurfaceMutation(method: string, params?: Record<string, unknown>): boolean {
  if (method.startsWith("Input.")) return true;
  if (method === "Runtime.evaluate") return params?.["readOnly"] !== true;
  return new Set([
    "DOM.focus",
    "DOM.setAttributeValue",
    "DOM.setFileInputFiles",
    "DOM.setNodeValue",
    "Page.handleJavaScriptDialog",
    "Runtime.callFunctionOn",
  ]).has(method);
}

export function isUnscopedSensitiveMutation(method: string): boolean {
  return (
    method === "Runtime.evaluate" ||
    method === "Runtime.callFunctionOn" ||
    method === "DOM.setAttributeValue" ||
    method === "DOM.setNodeValue"
  );
}

export function buildSensitiveSurfaceProbeExpression(
  method: string,
  params?: Record<string, unknown>,
): string {
  const point =
    method === "Input.dispatchMouseEvent" || method === "Input.dispatchDragEvent"
      ? { x: Number(params?.["x"]), y: Number(params?.["y"]) }
      : null;
  const mode = point !== null && Number.isFinite(point.x) && Number.isFinite(point.y) ? "point" : "active";
  const typing = method.startsWith("Input.");
  // A press, release or drag activates whatever is under the point; moves and wheel scrolls do not.
  const activation =
    method === "Input.dispatchDragEvent" ||
    (method === "Input.dispatchMouseEvent" &&
      (params?.["type"] === "mousePressed" || params?.["type"] === "mouseReleased"));
  return `(() => {
    // __goat2SensitiveSurfaceProbe: classification only; never read field values.
    const mode = ${JSON.stringify(mode)};
    const point = ${JSON.stringify(point)};
    const typing = ${JSON.stringify(typing)};
    const activation = ${JSON.stringify(activation)};
    const secretHint = /(?:passw(?:or)?d|passwd|passcode|secret|token|otp|totp|2fa|mfa|verification[-_ ]?code|security[-_ ]?code|api[-_ ]?key|private[-_ ]?key)/i;
    const cardHint = /(?:cvv|cvc|csc|card[-_ ]?num|credit[-_ ]?card|card[-_ ]?number)/i;
    const attr = (el, name) => typeof el.getAttribute === "function" ? (el.getAttribute(name) || "") : "";
    const fieldKind = (el) => {
      if (!el || el.nodeType !== 1) return null;
      const tag = el.tagName;
      const editable = tag === "INPUT" || tag === "TEXTAREA" || el.isContentEditable === true || attr(el, "role") === "textbox";
      if (!editable) return null;
      const type = tag === "INPUT" ? String(el.type || attr(el, "type") || "text").toLowerCase() : "";
      const ac = attr(el, "autocomplete").toLowerCase();
      if (type === "password" || ac.includes("password")) return "secret_input";
      if (ac.split(/\\s+/).includes("one-time-code")) return "one_time_code";
      if (/(?:^|\\s)cc-/u.test(ac)) return "payment_input";
      const hints = [el.id || "", attr(el, "name"), attr(el, "aria-label"), attr(el, "placeholder"), attr(el, "title")];
      if (el.labels) for (const label of el.labels) hints.push(label.textContent || "");
      const joined = hints.join(" ");
      if (cardHint.test(joined)) return "payment_input";
      if (secretHint.test(joined)) return "secret_input";
      return null;
    };
    const deepKind = (el) => {
      for (let cur = el; cur; cur = cur.parentElement) {
        const kind = fieldKind(cur);
        if (kind) return kind;
      }
      return null;
    };
    const isFrame = (el) => el && (el.tagName === "IFRAME" || el.tagName === "FRAME");
    const frameDocument = (el) => {
      try { return el.contentDocument || null; } catch { return null; }
    };
    // This document and every frame document it can read (same origin), bounded: a payment or authorization page or
    // a secret field inside a readable frame counts as if it were on the page itself.
    const docs = [];
    const collect = (doc, depth) => {
      if (!doc || docs.length >= 64) return;
      docs.push(doc);
      if (depth >= 8) return;
      for (const frame of doc.querySelectorAll("iframe,frame")) collect(frameDocument(frame), depth + 1);
    };
    collect(document, 0);
    const docPageKind = (doc) => {
      let path = "";
      let query = new URLSearchParams();
      try { path = doc.location.pathname.toLowerCase(); query = new URLSearchParams(doc.location.search); } catch {}
      const heading = [doc.title, ...Array.from(doc.querySelectorAll("h1,h2"), (el) => el.textContent || "")].join(" ");
      if (/(?:^|\\/)(?:checkout|payments?|pay)(?:\\/|$)/u.test(path) || /(?:checkout|payment(?: details)?)/i.test(heading)) return "payment";
      const oauthPath = /(?:oauth|oidc|authorize|consent)/u.test(path) && /(?:authorize|consent)/u.test(path);
      if (oauthPath || (query.has("client_id") && query.has("response_type"))) return "oauth_consent";
      return null;
    };
    let pageKind = null;
    for (const doc of docs) {
      const kind = docPageKind(doc);
      if (kind === "payment") { pageKind = kind; break; }
      if (kind) pageKind = kind;
    }
    // Follow focus through open shadow roots and same-origin frames; a focused frame of another origin cannot be
    // read, so typing into it is refused (fail closed).
    let target = document.activeElement;
    let unreadableFrame = false;
    for (let depth = 0; target && depth < 32; depth++) {
      if (target.shadowRoot && target.shadowRoot.activeElement) { target = target.shadowRoot.activeElement; continue; }
      if (isFrame(target)) {
        const inner = frameDocument(target);
        if (!inner) { unreadableFrame = true; break; }
        target = inner.activeElement;
        continue;
      }
      break;
    }
    let targetKind = mode === "active" ? (unreadableFrame ? (typing ? "unverifiable_frame" : null) : deepKind(target)) : null;
    // The element hit at the point decides: a readable frame is followed inside; a frame this page cannot read (or
    // one nested too deep) hides what the click activates, so a press, release or drag there is refused (fail closed).
    const kindAtPoint = (doc, x, y, depth) => {
      const stack = doc.elementsFromPoint(x, y);
      const hit = stack[0];
      if (isFrame(hit)) {
        const inner = depth < 8 ? frameDocument(hit) : null;
        if (!inner) return activation ? "unverifiable_frame" : null;
        const r = hit.getBoundingClientRect();
        return kindAtPoint(inner, x - r.left - hit.clientLeft, y - r.top - hit.clientTop, depth + 1);
      }
      for (const el of stack) {
        const kind = deepKind(el);
        if (kind) return kind;
      }
      return null;
    };
    if (mode === "point" && point) targetKind = kindAtPoint(document, point.x, point.y, 0);
    let hasSecretInputs = false;
    for (const doc of docs) {
      for (const el of doc.querySelectorAll("input,textarea,[contenteditable=true],[role=textbox]")) {
        if (fieldKind(el)) { hasSecretInputs = true; break; }
      }
      if (hasSecretInputs) break;
    }
    return { pageKind, targetKind, hasSecretInputs };
  })()`;
}

export function parseSensitiveSurfaceProbe(raw: unknown): SensitiveSurfaceProbe | null {
  if (!isRecord(raw) || !isRecord(raw["result"])) return null;
  const value = raw["result"]["value"];
  if (!isRecord(value) || typeof value["hasSecretInputs"] !== "boolean") return null;
  const pageKind = value["pageKind"];
  const targetKind = value["targetKind"];
  if (pageKind !== null && pageKind !== "payment" && pageKind !== "oauth_consent") return null;
  if (
    targetKind !== null &&
    targetKind !== "secret_input" &&
    targetKind !== "one_time_code" &&
    targetKind !== "payment_input" &&
    targetKind !== "unverifiable_frame"
  ) {
    return null;
  }
  return { pageKind, targetKind, hasSecretInputs: value["hasSecretInputs"] };
}

/**
 * Refuses (nothing sent) an agent action that would act on a payment or authorization page, type into a secret,
 * one-time-code or card field, fill from script while secret fields are present, or act on a frame the page cannot
 * inspect. Runs right before the command reaches the browser; an inspection that fails refuses too (fail closed).
 */
export async function assertSensitiveSurfaceAllowed(
  sendCommand: (method: string, params: Record<string, unknown>) => Promise<Record<string, unknown> | undefined>,
  tabUrl: string | undefined,
  method: string,
  params?: Record<string, unknown>,
): Promise<void> {
  if (!isSensitiveSurfaceMutation(method, params)) return;
  const pageKind = classifySensitivePageUrl(tabUrl);
  if (pageKind !== null) throw sensitiveSurfaceRefusal(pageKind);
  let probeRaw: Record<string, unknown> | undefined;
  try {
    probeRaw = await sendCommand("Runtime.evaluate", {
      expression: buildSensitiveSurfaceProbeExpression(method, params),
      returnByValue: true,
    });
  } catch {
    throw sensitiveSurfaceRefusal();
  }
  const probe = parseSensitiveSurfaceProbe(probeRaw);
  if (probe === null) throw sensitiveSurfaceRefusal();
  if (probe.pageKind !== null) throw sensitiveSurfaceRefusal(probe.pageKind);
  if (probe.targetKind !== null) throw sensitiveSurfaceRefusal(probe.targetKind);
  if (probe.hasSecretInputs && isUnscopedSensitiveMutation(method)) {
    throw sensitiveSurfaceRefusal("secret_input");
  }
}

function sensitiveSurfaceRefusal(
  kind?: SensitivePageKind | SensitiveTargetKind,
): BridgeOperationError {
  const message =
    kind === "payment" || kind === "payment_input"
      ? "Payment and checkout actions require the person."
      : kind === "oauth_consent"
        ? "Authorization approval requires the person."
        : kind === "one_time_code"
          ? "One-time codes require the person."
          : kind === "unverifiable_frame"
            ? "The target is in a frame GOAT cannot inspect from this page, so the action was refused."
            : kind === "secret_input"
              ? "Typing or filling secret fields requires the person."
              : "The sensitive-surface check was unavailable, so the action was refused.";
  return new BridgeOperationError({
    code: "sensitive_surface",
    message,
    nothingSent: true,
    nextStep: "Ask the person to complete the sensitive step, then observe the page again.",
  });
}
