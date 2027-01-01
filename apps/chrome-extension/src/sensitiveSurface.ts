// Fail-closed classification for pages and fields where agent actions require a person.

import { SENSITIVE_CARD_PART_PATTERN, SENSITIVE_FIELD_LABEL_PATTERN, SENSITIVE_NAME_PART_PATTERN } from "@goat2/secret-redaction";
import { ISOLATED_WORLD_NAME, OWN_BAR } from "./controlBar.ts";
import { BridgeOperationError, isRecord, type CommandEffect } from "./protocol.ts";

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

export function isSensitiveSurfaceMutation(
  method: string,
  params?: Record<string, unknown>,
  effect: CommandEffect = "act",
): boolean {
  if (method.startsWith("Input.")) return true;
  if (effect !== "act") return false;
  if (method === "Runtime.evaluate") return params?.["readOnly"] !== true;
  return new Set([
    "DOM.focus",
    "DOM.setAttributeValue",
    "DOM.setFileInputFiles",
    "DOM.setNodeValue",
    "Page.handleJavaScriptDialog",
    "Page.startScreencast",
    "Runtime.callFunctionOn",
  ]).has(method);
}

export function isUnscopedSensitiveMutation(method: string): boolean {
  return (
    method === "Page.startScreencast" ||
    method === "Runtime.evaluate" ||
    method === "Runtime.callFunctionOn" ||
    method === "DOM.setAttributeValue" ||
    method === "DOM.setNodeValue"
  );
}

const FIELD_CHECKS = `
    const labelHint = ${SENSITIVE_FIELD_LABEL_PATTERN};
    const secretHint = ${SENSITIVE_NAME_PART_PATTERN};
    const cardHint = ${SENSITIVE_CARD_PART_PATTERN};
    const holdsNoText = ["button", "checkbox", "color", "image", "radio", "range", "reset", "submit"];
    const attr = (el, name) => typeof el.getAttribute === "function" ? (el.getAttribute(name) || "") : "";
    const drawnAsDots = (el) => {
      try {
        const drawn = el.ownerDocument.defaultView.getComputedStyle(el).getPropertyValue("-webkit-text-security");
        return drawn !== "" && drawn !== "none";
      } catch { return false; }
    };
    const fieldKind = (el) => {
      if (!el || el.nodeType !== 1) return null;
      const tag = el.tagName;
      const editable = tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT" || el.isContentEditable === true || attr(el, "role") === "textbox";
      if (!editable) return null;
      const type = tag === "INPUT" ? String(el.type || attr(el, "type") || "text").toLowerCase() : "";
      const ac = attr(el, "autocomplete").toLowerCase();
      if (type === "password" || ac.includes("password")) return "secret_input";
      if (ac.split(/\\s+/).includes("one-time-code")) return "one_time_code";
      if (/(?:^|\\s)cc-/u.test(ac)) return "payment_input";
      if (holdsNoText.includes(type)) return null;
      const hints = [el.id || "", attr(el, "name"), attr(el, "aria-label"), attr(el, "placeholder"), attr(el, "title")];
      if (el.labels) for (const label of el.labels) hints.push(label.textContent || "");
      for (const id of attr(el, "aria-labelledby").split(/\\s+/)) {
        const label = id && el.getRootNode().getElementById?.(id);
        if (label) hints.push(label.textContent || "");
      }
      const joined = hints.join(" ");
      if (cardHint.test(joined)) return "payment_input";
      if (secretHint.test(joined) || labelHint.test(joined) || drawnAsDots(el)) return "secret_input";
      return null;
    };
    const deepKind = (el) => {
      for (let cur = el; cur; cur = cur.parentElement || cur.getRootNode().host) {
        // A press on a label goes on to the field it names.
        const kind = fieldKind(cur) || (cur.tagName === "LABEL" ? fieldKind(cur.control) : null);
        if (kind) return kind;
      }
      return null;
    };
`;

// Only locally catalogued scripts with a guard in the same isolated-world call can act beside a secret.
// The marker stays in the worker and cannot be supplied by a CDP caller.
const checkedControls = new WeakSet<object>();

export function controlScriptParams(
  id: string,
  script: string,
  params: Record<string, unknown> = {},
): Record<string, unknown> {
  const args = params["arguments"];
  const select = id === "select_option_by_id";
  const input = Array.isArray(args) && args.length === 1 && isRecord(args[0]) ? args[0]["value"] : undefined;
  const caret = id === "replace_field" && isRecord(input) && input["phase"] === "ends";
  const took = id === "replace_field" && isRecord(input) && input["phase"] === "took";
  if ((!select && !caret && !took && id !== "set_value_by_id") || !Number.isSafeInteger(params["executionContextId"]) ||
      !isRecord(input) || !Number.isSafeInteger(input["backendNodeId"])) {
    return { ...params, functionDeclaration: script };
  }
  const functionDeclaration = `(function (args) {
    ${FIELD_CHECKS}
    const ref = globalThis.__goat2_isolated_reg__?.idToEl.get(args.backendNodeId);
    const field = ref instanceof WeakRef ? ref.deref() : ref;
    // The catalog's read-only kept phase checks the pinned list or its unique replacement.
    const readback = ${select} && args.phase === "kept";
    if (!readback && !${took} && (!field?.isConnected || deepKind(field))) return "field_mismatch";
    if (${took} && deepKind(globalThis.__goat2_replace_pin__?.field)) return "gone";
    if (${caret} && deepKind(field.getRootNode().activeElement)) return "field_mismatch";
    if (${select} && args.phase === "choose" && globalThis.__goat2_select_pin__?.el !== field) return "field_mismatch";
    return (${script})(args);
  })`;
  const checked = { ...params, functionDeclaration };
  checkedControls.add(checked);
  return checked;
}

function scopedCommand(method: string, params: Record<string, unknown> | undefined): boolean {
  if (!params) return false;
  if (method === "Runtime.callFunctionOn") return checkedControls.has(params);
  // No identifiers, property access, strings, calls or assignments. Arbitrary page code remains an act.
  const expression = params["expression"];
  return method === "Runtime.evaluate" && typeof expression === "string" &&
    /^\s*\d+(?:\.\d+)?(?:\s*[-+*/%]\s*\d+(?:\.\d+)?)*\s*$/u.test(expression);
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
    ${FIELD_CHECKS}
    const isFrame = (el) => el && (el.tagName === "IFRAME" || el.tagName === "FRAME");
    const frameDocument = (el) => {
      try { return el.contentDocument || null; } catch { return null; }
    };
    // This document, every frame document it can read (same origin) and every open shadow root in them, bounded: a
    // payment or authorization page or a secret field in there counts as if it were on the page itself.
    const docs = [];
    const roots = [];
    let unwalked = false;
    const collect = (root, frames, shadows) => {
      if (frames > 8 || shadows > 32 || docs.length >= 64 || roots.length >= 20000) { unwalked = true; return; }
      if (!root.host) docs.push(root);
      roots.push(root);
      for (const el of root.querySelectorAll("*")) {
        if (el.shadowRoot) collect(el.shadowRoot, frames, shadows + 1);
        const inner = isFrame(el) ? frameDocument(el) : null;
        if (inner) collect(inner, frames + 1, shadows);
      }
    };
    collect(document, 0, 0);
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
    // Open shadow roots are looked into at every layer under the point.
    const seen = new Set();
    const kindAtPoint = (root, x, y, depth, onTop) => {
      seen.add(root);
      // Input passes through GOAT's own control bar, so what lies under it is judged.
      const stack = root.elementsFromPoint(x, y).filter((el) => el !== ${OWN_BAR});
      const hit = stack[0];
      if (onTop && isFrame(hit)) {
        const inner = depth < 8 ? frameDocument(hit) : null;
        if (!inner) return activation ? "unverifiable_frame" : null;
        const r = hit.getBoundingClientRect();
        return kindAtPoint(inner, x - r.left - hit.clientLeft, y - r.top - hit.clientTop, depth + 1, true);
      }
      for (const el of stack) {
        const shadow = el.shadowRoot;
        const kind = deepKind(el) || (shadow && !seen.has(shadow) ? kindAtPoint(shadow, x, y, depth, onTop && el === hit) : null);
        if (kind) return kind;
      }
      return null;
    };
    if (mode === "point" && point) targetKind = kindAtPoint(document, point.x, point.y, 0, true);
    // What was not walked may hold a secret field (fail closed).
    if (unwalked && ${scopedCommand(method, params)}) return null;
    const hasSecretInputs = unwalked || roots.some((root) =>
      Array.from(root.querySelectorAll("input,textarea,select,[contenteditable],[role=textbox]")).some((el) => fieldKind(el) !== null));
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

type SendCommand = (
  method: string,
  params: Record<string, unknown>,
) => Promise<Record<string, unknown> | undefined>;

/**
 * Evaluates in the extension's own world of the target's top frame, where page scripts cannot change what the probe
 * reads. The browser returns the same world for a document each time, so no context id is kept: after a navigation a
 * kept one can name another document. frameId is the last one known and is looked up again when it fails.
 */
async function evaluateInOwnWorld(
  sendCommand: SendCommand,
  frameId: string | null,
  expression: string,
): Promise<Record<string, unknown> | undefined> {
  const evaluateIn = async (id: unknown) => {
    const world = await sendCommand("Page.createIsolatedWorld", {
      frameId: id,
      worldName: ISOLATED_WORLD_NAME,
      grantUniveralAccess: false,
    });
    const contextId = world?.["executionContextId"];
    if (typeof contextId !== "number") throw new Error("No isolated world for the page");
    return sendCommand("Runtime.evaluate", { contextId, expression, returnByValue: true });
  };
  if (frameId !== null && frameId !== "") {
    try {
      return await evaluateIn(frameId);
    } catch {
      // The frame or its document was replaced; ask which one is there now.
    }
  }
  const tree = (await sendCommand("Page.getFrameTree", {}))?.["frameTree"];
  const frame = isRecord(tree) ? tree["frame"] : undefined;
  return evaluateIn(isRecord(frame) ? frame["id"] : undefined);
}

/**
 * Refuses (nothing sent) an agent action that would act on a payment or authorization page, type into a secret,
 * one-time-code or card field, fill from script while secret fields are present, or act on a frame the page cannot
 * inspect. Runs right before the command reaches the browser; an inspection that fails refuses too (fail closed).
 */
export async function assertSensitiveSurfaceAllowed(
  sendCommand: SendCommand,
  tabUrl: string | undefined,
  method: string,
  params?: Record<string, unknown>,
  frameId: string | null = null,
  effect: CommandEffect = "act",
): Promise<void> {
  if (!isSensitiveSurfaceMutation(method, params, effect)) return;
  const pageKind = classifySensitivePageUrl(tabUrl);
  if (pageKind !== null) throw sensitiveSurfaceRefusal(pageKind);
  let probeRaw: Record<string, unknown> | undefined;
  try {
    probeRaw = await evaluateInOwnWorld(
      sendCommand,
      frameId,
      buildSensitiveSurfaceProbeExpression(method, params),
    );
  } catch {
    throw sensitiveSurfaceRefusal();
  }
  const probe = parseSensitiveSurfaceProbe(probeRaw);
  if (probe === null) throw sensitiveSurfaceRefusal();
  if (probe.pageKind !== null) throw sensitiveSurfaceRefusal(probe.pageKind);
  if (probe.targetKind !== null) throw sensitiveSurfaceRefusal(probe.targetKind);
  if (probe.hasSecretInputs && isUnscopedSensitiveMutation(method) && !scopedCommand(method, params)) {
    throw sensitiveSurfaceRefusal("secret_input");
  }
}

export function sensitiveSurfaceRefusal(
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
