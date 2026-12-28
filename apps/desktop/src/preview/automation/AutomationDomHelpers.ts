// Internal CDP helpers for Manager.ts -> AutomationTabSource (Wave A-2): selector lookup, file upload,
// select option, text selection, and bounded expression evaluation. Every call runs through Manager.sessionFor,
// so DevTools refusal and live-guest checks apply identically to observe() and cdp().
import { createHmac, randomBytes } from "node:crypto";
import { SENSITIVE_FIELD_PAGE_SOURCE } from "@goat2/secret-redaction";
import { createCredentialFillHelpers } from "./AutomationCredentialFill.ts";
import { tabFetchExpression } from "./AutomationTabFetchScript.ts";
import { DRAGGABLE_AT_POINT_SCRIPT, probeDraggableInIsolatedWorld } from "./DragProbe.ts";
import { probeClickTargetAcrossFrames, scrollClearOfStickyInIsolatedWorld, type ClickTargetState, type FrameSendLookup } from "./ClickTargetProbe.ts";
import { evaluateProvenReadOnly } from "./ReadOnlyEvaluate.ts";
import { querySelectorWithRetry, settleAfterScrollFrame } from "./AutomationTabReadiness.ts";
import {
  classifyEditableInputViaCdp,
  setSpecializedInputViaCdp,
  uploadViaFileChooserIntercept,
  type EditableInputKind,
  type FileUploadStatus,
} from "./FileChooserAndInputs.ts";
import { OWNER_REALM_VALUE_SOURCE } from "./OwnerRealmValue.ts";

export type DebuggerSend = (method: string, params?: Record<string, unknown>) => Promise<unknown>;

export interface LiveSession {
  readonly isDestroyed: () => boolean;
  readonly isDevToolsOpened: () => boolean;
  readonly send: DebuggerSend;
  readonly chooserSessionId?: () => string | undefined;
  readonly sendMain?: DebuggerSend;
  /** Never refused, also when the agent just lost the tab: undoes what the helper itself pressed or switched on, nothing else. */
  readonly letGo?: { readonly send: DebuggerSend; readonly sendMain: DebuggerSend };
  readonly onMessage?: (listener: (event: unknown, method: string, params: unknown, sessionId?: string) => void) => void;
  readonly offMessage?: (listener: (event: unknown, method: string, params: unknown, sessionId?: string) => void) => void;
  readonly runAsAgentInput?: <T>(opts: { readonly kind: "pointer" | "key"; readonly presses?: boolean }, fn: () => Promise<T>) => Promise<T>;
}

export type SessionLookup = (tabId: string, frameId?: string) => Promise<LiveSession | "devtools_open" | "unavailable" | null>;

interface DescribedNode {
  readonly nodeName?: string;
  readonly backendNodeId?: number;
  readonly attributes?: ReadonlyArray<string>;
}

function getAttr(attributes: ReadonlyArray<string> | undefined, name: string): string | null {
  if (!attributes) return null;
  const target = name.toLowerCase();
  for (let index = 0; index + 1 < attributes.length; index += 2) {
    if (attributes[index]?.toLowerCase() === target) return attributes[index + 1] ?? "";
  }
  return null;
}


function decodeHtmlEntities(input: string): string {
  return input
    .replace(/&nbsp;/gi, " ")
    .replace(/&amp;/gi, "&")
    .replace(/&lt;/gi, "<")
    .replace(/&gt;/gi, ">")
    .replace(/&quot;/gi, '"')
    .replace(/&#39;|&apos;/gi, "'")
    .replace(/&#(\d+);/g, (_m, dec: string) => {
      const code = Number(dec);
      return Number.isFinite(code) && code >= 0 && code <= 0x10ffff ? String.fromCodePoint(code) : "";
    })
    .replace(/&#x([0-9a-f]+);/gi, (_m, hex: string) => {
      const code = Number.parseInt(hex, 16);
      return Number.isFinite(code) && code >= 0 && code <= 0x10ffff ? String.fromCodePoint(code) : "";
    });
}

function stripBlockedHtmlBlocks(html: string): string {
  let out = html.replace(/<!--[\s\S]*?-->/g, "");
  for (const tag of ["script", "style", "noscript"]) {
    const pattern = new RegExp(`<${tag}\\b[^>]*>[\\s\\S]*?<\\/${tag}>`, "gi");
    out = out.replace(pattern, "");
  }
  return out;
}

/** Renders HTML to structured markdown or plain text, stripping script/style/noscript blocks. */
export function renderFetchedHtml(html: string, format: "markdown" | "text"): string {
  let body = stripBlockedHtmlBlocks(html);
  if (format === "markdown") {
    body = body
      .replace(/<h([1-6])\b[^>]*>([\s\S]*?)<\/h\1>/gi, (_m, lvl: string, inner: string) => {
        const clean = decodeHtmlEntities(inner.replace(/<[^>]+>/g, "")).trim();
        return clean ? `\n\n${"#".repeat(Number(lvl))} ${clean}\n\n` : "\n";
      })
      .replace(/<a\b[^>]*href=["']([^"']+)["'][^>]*>([\s\S]*?)<\/a>/gi, (_m, href: string, inner: string) => {
        const label = decodeHtmlEntities(inner.replace(/<[^>]+>/g, "")).trim();
        return label ? `[${label}](${href.trim()})` : href.trim();
      })
      .replace(/<li\b[^>]*>([\s\S]*?)<\/li>/gi, (_m, inner: string) => {
        const clean = decodeHtmlEntities(inner.replace(/<[^>]+>/g, "")).trim();
        return clean ? `\n- ${clean}` : "";
      })
      .replace(/<code\b[^>]*>([\s\S]*?)<\/code>/gi, (_m, inner: string) => {
        const clean = decodeHtmlEntities(inner.replace(/<[^>]+>/g, "")).trim();
        return clean ? `\`${clean}\`` : "";
      });
  }
  body = body
    .replace(/<(?:br|hr)\b[^>]*\/?>/gi, "\n")
    .replace(/<\/(?:p|div|section|article|header|footer|main|aside|tr|li|blockquote|pre|h[1-6])>/gi, "\n")
    .replace(/<[^>]+>/g, "");
  const decoded = decodeHtmlEntities(body);
  return decoded
    .replace(/\r\n?/g, "\n")
    .split("\n")
    .map((line) => line.replace(/[ \t]+/g, " ").trim())
    .join("\n")
    .replace(/\n{3,}/g, "\n\n")
    .trim();
}

function classifyFetchError(message: string, crossOrigin: boolean): "cors" | "csp" | "dns" | "network" {
  const lower = message.toLowerCase();
  if (lower.includes("content security policy") || lower.includes("csp") || lower.includes("refused to connect")) return "csp";
  if (lower.includes("enotfound") || lower.includes("err_name_not_resolved") || lower.includes("dns") || lower.includes("name not resolved")) return "dns";
  if (lower.includes("cors") || lower.includes("cross-origin") || lower.includes("access-control")) return "cors";
  if (crossOrigin && lower.includes("failed to fetch")) return "cors";
  return "network";
}

function mapSessionError(session: LiveSession): "devtools_open" | "unavailable" | null {
  if (session.isDestroyed()) return null;
  return session.isDevToolsOpened() ? "devtools_open" : "unavailable";
}

async function resolveNodeOrActiveObject(
  found: LiveSession,
  backendNodeId: number | undefined,
  fallbackExpr: string,
): Promise<string | null> {
  if (backendNodeId !== undefined) {
    const resolved = (await found.send("DOM.resolveNode", { backendNodeId })) as { object?: { objectId?: string } };
    return resolved.object?.objectId ?? null;
  }
  const evaluated = (await found.send("Runtime.evaluate", {
    expression: fallbackExpr,
    returnByValue: false,
  })) as { result?: { objectId?: string } };
  return evaluated.result?.objectId ?? null;
}

const RELEASE_OBJECT = async (found: LiveSession, objectId: string | null): Promise<void> => {
  if (!objectId) return;
  await found.send("Runtime.releaseObject", { objectId }).catch(() => undefined);
};

export interface DomFetchOk {
  readonly kind: "ok";
  readonly url: string;
  readonly status: number;
  readonly ok: boolean;
  readonly contentType: string;
  readonly text: string;
  readonly truncated: boolean;
  readonly byteLength?: number;
}

export interface DomFetchError {
  readonly kind: "fetch_error";
  readonly detail: "cors" | "csp" | "dns" | "network";
}

export interface DomFillOutcome {
  readonly delivery: "complete" | "partial" | "none";
  readonly filledFields: ReadonlyArray<string>;
}

export interface DomElementProbe {
  readonly exists: boolean;
  readonly checked?: boolean;
  readonly filled?: boolean;
  readonly selectedHash?: string;
  readonly states?: ReadonlyArray<string>;
  readonly textHash?: string;
  readonly valueHash?: string;
}

export { DRAGGABLE_AT_POINT_SCRIPT } from "./DragProbe.ts";

export function createAutomationDomHelpers(sessionFor: SessionLookup) {
  // Hashes of page text leave this module keyed: without the key, which never reaches a page, they cannot be matched
  // against a dictionary. Equal text gives equal hashes only within one tab of one app session.
  const hashKey = randomBytes(32);
  const keyedHash = (tabId: string, field: string, digest: string): string =>
    createHmac("sha256", hashKey).update([tabId, field, digest].join("\u0000")).digest("hex").slice(0, 16);
  const frameSendLookup = (tabId: string): FrameSendLookup => async (frameId) => {
    const session = await sessionFor(tabId, frameId);
    return session === null || typeof session === "string" ? null : (method, params) => session.send(method, params);
  };
  return {
    ...createCredentialFillHelpers(sessionFor),
    querySelector: (tabId: string, selector: string) => querySelectorWithRetry(sessionFor, tabId, selector),
    settleAfterScroll: (tabId: string, frameId?: string) => settleAfterScrollFrame(sessionFor, tabId, frameId),

    async uploadFiles(tabId: string, backendNodeId: number, files: ReadonlyArray<string>, frameId?: string, deadlineAt?: number, directory = false): Promise<FileUploadStatus | "devtools_open" | null> {
      const found = await sessionFor(tabId, frameId);
      if (found === null || typeof found === "string") return found;
      try {
        const described = (await found.send("DOM.describeNode", { backendNodeId })) as { node?: DescribedNode };
        const node = described.node;
        if (!node || getAttr(node.attributes, "disabled") !== null || getAttr(node.attributes, "aria-disabled")?.toLowerCase() === "true") return "field_mismatch";
        const tag = (node.nodeName ?? "").toUpperCase();
        const inputType = tag === "INPUT" ? (getAttr(node.attributes, "type") ?? "text").toLowerCase() : "";
        if (tag === "TEXTAREA" || tag === "SELECT") return "field_mismatch";
        if (tag === "INPUT" && inputType !== "file" && inputType !== "button" && inputType !== "image") return "field_mismatch";
        const isFileInput = tag === "INPUT" && inputType === "file";
        if (!isFileInput) {
          return await uploadViaFileChooserIntercept(found, backendNodeId, files, { tabId, directory, sendForFrame: frameSendLookup(tabId), ...(frameId !== undefined ? { triggerFrameId: frameId } : {}), ...(deadlineAt !== undefined ? { deadlineAt } : {}) });
        }
        // Chromium enumerates one directory for a webkitdirectory input and takes plain files for any other.
        if ((getAttr(node.attributes, "webkitdirectory") !== null) !== directory) return "params_not_allowed";
        if (files.length > 1 && getAttr(node.attributes, "multiple") === null) return "params_not_allowed";
        await found.send("DOM.setFileInputFiles", { backendNodeId, files: [...files] });
        return "ok";
      } catch {
        return mapSessionError(found);
      }
    },

    async classifyEditableInput(tabId: string, backendNodeId?: number, frameId?: string): Promise<EditableInputKind | "field_mismatch" | "devtools_open" | "unavailable" | null> {
      const found = await sessionFor(tabId, frameId);
      if (found === null || typeof found === "string") return found;
      try { return await classifyEditableInputViaCdp(found, backendNodeId); } catch { return mapSessionError(found); }
    },

    async setSpecializedInputValue(tabId: string, backendNodeId: number, value: string, frameId?: string): Promise<"ok" | "not_specialized" | "field_mismatch" | "unknown_after_effect" | "devtools_open" | "unavailable" | null> {
      const found = await sessionFor(tabId, frameId);
      if (found === null || typeof found === "string") return found;
      try { return await setSpecializedInputViaCdp(found, backendNodeId, value); } catch { return mapSessionError(found); }
    },

    async selectOption(
      tabId: string,
      backendNodeId: number,
      opts: { readonly value?: string; readonly label?: string; readonly values?: ReadonlyArray<string>; readonly frameId?: string },
    ): Promise<"ok" | "field_mismatch" | "params_not_allowed" | "unknown_after_effect" | "devtools_open" | "unavailable" | null> {
      const found = await sessionFor(tabId, opts.frameId);
      if (found === null || typeof found === "string") return found;
      let objectId: string | null = null;
      try {
        const described = (await found.send("DOM.describeNode", { backendNodeId })) as { node?: DescribedNode };
        if (described.node?.nodeName?.toUpperCase() !== "SELECT") return "field_mismatch";
        const resolved = (await found.send("DOM.resolveNode", { backendNodeId })) as { object?: { objectId?: string } };
        objectId = resolved.object?.objectId ?? null;
        if (!objectId) return "unavailable";
        const fn = `function(targetValue, targetLabel, targetValues) {${OWNER_REALM_VALUE_SOURCE}
          if (!this || this.tagName !== "SELECT") return "mismatch";
          if (this.disabled) return "mismatch";
          const isOptDisabled = (opt) => Boolean(opt.disabled || (typeof opt.closest === "function" && opt.closest("optgroup")?.disabled));
          const options = Array.from(this.options || []);
          const matchesWanted = (opt, wanted) => {
            if (opt.value === wanted) return true;
            const lbl = (opt.label || opt.textContent || "").trim();
            return lbl === wanted;
          };
          // The option is marked after the value: two options may share one value, and the value picks the first.
          const choose = (opt) => {
            const previous = goatWriteValue(this, opt.value);
            opt.selected = true;
            goatNotifyValue(this, previous);
          };
          if (Array.isArray(targetValues)) {
            if (targetValues.length === 0) return "not_found";
            if (targetValues.length > 1 && !this.multiple) return "not_multiple";
            const matched = [];
            for (const wanted of targetValues) {
              const foundOpt = options.find((opt) => matchesWanted(opt, wanted));
              if (!foundOpt) return "not_found";
              if (isOptDisabled(foundOpt)) return "mismatch";
              matched.push(foundOpt);
            }
            if (this.multiple) {
              const previous = this.value;
              const matchedSet = new Set(matched);
              for (const opt of options) opt.selected = matchedSet.has(opt);
              goatNotifyValue(this, previous);
            } else {
              choose(matched[0]);
            }
            return "ok";
          }
          const match = options.find((opt) => {
            if (targetValue !== null && opt.value === targetValue) return true;
            if (targetLabel !== null) {
              const label = (opt.label || opt.textContent || "").trim();
              if (label === targetLabel) return true;
            }
            return false;
          });
          if (!match) return "not_found";
          if (isOptDisabled(match)) return "mismatch";
          choose(match);
          return "ok";
        }`;
        const response = (await found.send("Runtime.callFunctionOn", {
          objectId,
          functionDeclaration: fn,
          arguments: [
            { value: opts.value ?? null },
            { value: opts.label ?? null },
            { value: opts.values ? [...opts.values] : null },
          ],
          returnByValue: true,
        })) as { exceptionDetails?: unknown; result?: { value?: unknown } };
        // The script can throw after the option was set (a page hook on the control).
        if (response.exceptionDetails !== undefined) return "unknown_after_effect";
        const outcome = response.result?.value;
        if (outcome === "ok") return "ok";
        if (outcome === "mismatch") return "field_mismatch";
        if (outcome === "not_found" || outcome === "not_multiple") return "params_not_allowed";
        return "unavailable";
      } catch {
        return mapSessionError(found);
      } finally {
        await RELEASE_OBJECT(found, objectId);
      }
    },

    async selectTextInNode(
      tabId: string,
      backendNodeId: number,
      opts: {
        readonly text: string;
        readonly occurrence?: number;
        readonly prefix?: string;
        readonly suffix?: string;
        readonly selection?: "text" | "cursor_before" | "cursor_after";
        readonly frameId?: string;
      },
    ): Promise<"ok" | "field_mismatch" | "params_not_allowed" | "devtools_open" | "unavailable" | null> {
      const found = await sessionFor(tabId, opts.frameId);
      if (found === null || typeof found === "string") return found;
      let objectId: string | null = null;
      try {
        const resolved = (await found.send("DOM.resolveNode", { backendNodeId })) as { object?: { objectId?: string } };
        objectId = resolved.object?.objectId ?? null;
        if (!objectId) return "unavailable";
        const fn = `function(needle, occurrence, prefix, suffix, mode) {
          if (!this || !needle) return "not_found";
          const findMatch = (haystack) => {
            let count = 0;
            let from = 0;
            while (from <= haystack.length) {
              const idx = haystack.indexOf(needle, from);
              if (idx === -1) return null;
              const prefixOk = !prefix || (idx >= prefix.length && haystack.slice(idx - prefix.length, idx) === prefix);
              const end = idx + needle.length;
              const suffixOk = !suffix || haystack.slice(end, end + suffix.length) === suffix;
              if (prefixOk && suffixOk) {
                if (count === occurrence) return { start: idx, end };
                count += 1;
              }
              from = idx + 1;
            }
            return null;
          };
          if (typeof this.setSelectionRange === "function" && typeof this.value === "string") {
            // An email, number or date input has no text selection: this is null there, and setSelectionRange throws.
            if (this.selectionStart === null) return "no_selection";
            const found = findMatch(this.value);
            if (!found) return "not_found";
            if (typeof this.focus === "function") this.focus();
            const start = mode === "cursor_after" ? found.end : found.start;
            const end = mode === "cursor_before" ? found.start : found.end;
            try { this.setSelectionRange(start, end); } catch { return "no_selection"; }
            return "ok";
          }
          const walker = document.createTreeWalker(this, NodeFilter.SHOW_TEXT);
          const segments = [];
          let full = "";
          let current = walker.nextNode();
          while (current) {
            const val = current.nodeValue || "";
            segments.push({ node: current, start: full.length, end: full.length + val.length });
            full += val;
            current = walker.nextNode();
          }
          const found = findMatch(full);
          if (!found) return "not_found";
          const locate = (offset) => {
            for (const seg of segments) {
              if (offset >= seg.start && offset <= seg.end) return { node: seg.node, offset: offset - seg.start };
            }
            const last = segments[segments.length - 1];
            return last ? { node: last.node, offset: last.end - last.start } : null;
          };
          const startPos = locate(mode === "cursor_after" ? found.end : found.start);
          const endPos = locate(mode === "cursor_before" ? found.start : found.end);
          if (!startPos || !endPos) return "not_found";
          const range = document.createRange();
          range.setStart(startPos.node, startPos.offset);
          range.setEnd(endPos.node, endPos.offset);
          const sel = window.getSelection();
          if (!sel) return "not_found";
          sel.removeAllRanges();
          sel.addRange(range);
          return "ok";
        }`;
        const response = (await found.send("Runtime.callFunctionOn", {
          objectId,
          functionDeclaration: fn,
          arguments: [
            { value: opts.text },
            { value: Math.max(0, Math.floor(opts.occurrence ?? 0)) },
            { value: opts.prefix ?? "" },
            { value: opts.suffix ?? "" },
            { value: opts.selection ?? "text" },
          ],
          returnByValue: true,
        })) as { result?: { value?: unknown } };
        const outcome = response.result?.value;
        return outcome === "ok" ? "ok" : outcome === "no_selection" ? "field_mismatch" : "params_not_allowed";
      } catch {
        return mapSessionError(found);
      } finally {
        await RELEASE_OBJECT(found, objectId);
      }
    },

    async evaluateExpression(
      tabId: string,
      expression: string,
      timeoutMs: number,
    ): Promise<
      | { readonly value: unknown; readonly readOnly?: true }
      | { readonly error: "evaluation_failed"; readonly syntaxError: boolean }
      | "devtools_open"
      | "unavailable"
      | "expired"
      | null
    > {
      const found = await sessionFor(tabId);
      if (found === null || typeof found === "string") return found;
      const startedAt = Date.now();
      const proven = await evaluateProvenReadOnly((method, params) => found.send(method, params), expression, timeoutMs);
      if (proven) return { value: proven.value, readOnly: true };
      const remainingMs = Math.max(100, timeoutMs - (Date.now() - startedAt));
      let timer: ReturnType<typeof setTimeout> | undefined;
      try {
        const evalPromise = found.send("Runtime.evaluate", {
          expression,
          returnByValue: true,
          awaitPromise: true,
          timeout: remainingMs,
        }) as Promise<{
          result?: { value?: unknown; type?: string; className?: string };
          exceptionDetails?: {
            exception?: { className?: string };
            stackTrace?: { callFrames?: ReadonlyArray<unknown>; parent?: unknown };
            text?: string;
          };
        }>;
        const timeoutPromise = new Promise<"timed_out">((resolve) => {
          timer = setTimeout(() => resolve("timed_out"), remainingMs + 250);
        });
        const settled = await Promise.race([evalPromise, timeoutPromise]);
        if (settled === "timed_out") return "expired";
        if (settled.exceptionDetails !== undefined) {
          const className = settled.exceptionDetails.exception?.className ?? settled.result?.className;
          const stack = settled.exceptionDetails.stackTrace;
          const hasRuntimeFrames =
            stack !== undefined &&
            ((Array.isArray(stack.callFrames) && stack.callFrames.length > 0) || stack.parent !== undefined);
          return { error: "evaluation_failed", syntaxError: className === "SyntaxError" && !hasRuntimeFrames };
        }
        return { value: settled.result?.value ?? null };
      } catch {
        return mapSessionError(found);
      } finally {
        clearTimeout(timer);
      }
    },

    async fetchInTab(
      tabId: string,
      url: string,
      opts: { readonly format?: "markdown" | "text"; readonly timeoutMs: number },
    ): Promise<DomFetchOk | DomFetchError | "params_not_allowed" | "devtools_open" | "unavailable" | "expired" | null> {
      let parsedUrl: URL;
      try {
        parsedUrl = new URL(url);
      } catch {
        return "params_not_allowed";
      }
      if (parsedUrl.protocol !== "http:" && parsedUrl.protocol !== "https:") return "params_not_allowed";
      const found = await sessionFor(tabId);
      if (found === null || typeof found === "string") return found;
      const format = opts.format ?? "markdown";
      const timeoutMs = Math.max(100, Math.min(opts.timeoutMs, 15_000));
      let timer: ReturnType<typeof setTimeout> | undefined;
      try {
        const expr = tabFetchExpression(parsedUrl.toString(), timeoutMs);
        const evalPromise = found.send("Runtime.evaluate", {
          expression: expr,
          returnByValue: true,
          awaitPromise: true,
          timeout: timeoutMs,
        }) as Promise<{ result?: { value?: Record<string, unknown> }; exceptionDetails?: unknown }>;
        const timeoutPromise = new Promise<"timed_out">((resolve) => {
          timer = setTimeout(() => resolve("timed_out"), timeoutMs + 250);
        });
        const settled = await Promise.race([evalPromise, timeoutPromise]);
        if (settled === "timed_out") return "expired";
        if (settled.exceptionDetails !== undefined) return "unavailable";
        const val = settled.result?.value;
        if (!val || typeof val !== "object") return "unavailable";
        if (val["kind"] === "err") {
          const msg = typeof val["message"] === "string" ? val["message"] : "";
          const crossOrigin = val["crossOrigin"] === true;
          return { kind: "fetch_error", detail: classifyFetchError(msg, crossOrigin) };
        }
        if (val["kind"] !== "ok") return "unavailable";
        const contentType = typeof val["contentType"] === "string" ? val["contentType"] : "";
        // PDF bytes arrive as base64 and go on as latin1 text (one character per byte) for extraction.
        const rawBody =
          typeof val["bodyBase64"] === "string" ? Buffer.from(val["bodyBase64"], "base64").toString("latin1") : typeof val["body"] === "string" ? val["body"] : "";
        const isHtml = /\b(?:text\/html|application\/xhtml\+xml)\b/i.test(contentType);
        const text = isHtml ? renderFetchedHtml(rawBody, format) : rawBody;
        const byteLength = typeof val["byteLength"] === "number" && Number.isFinite(val["byteLength"]) ? val["byteLength"] : undefined;
        return {
          kind: "ok",
          url: typeof val["url"] === "string" ? val["url"] : parsedUrl.toString(),
          status: typeof val["status"] === "number" ? val["status"] : 0,
          ok: val["ok"] === true,
          contentType,
          text,
          truncated: val["truncated"] === true,
          ...(byteLength !== undefined ? { byteLength } : {}),
        };
      } catch {
        return mapSessionError(found);
      } finally {
        clearTimeout(timer);
      }
    },

    async mainFrameLoaderId(tabId: string): Promise<string | null> {
      const found = await sessionFor(tabId);
      if (found === null || typeof found === "string") return null;
      for (let attempt = 0; attempt < 2; attempt += 1) {
        try {
          const tree = (await found.send("Page.getFrameTree", {})) as { frameTree?: { frame?: { loaderId?: unknown } } };
          const id = tree?.frameTree?.frame?.loaderId;
          return typeof id === "string" && id.length > 0 ? id : null;
        } catch {
          if (attempt > 0 || found.isDestroyed() || found.isDevToolsOpened()) return null;
        }
      }
      return null;
    },

    async mainFrameHistoryEntryId(tabId: string): Promise<number | null> {
      const found = await sessionFor(tabId);
      if (found === null || typeof found === "string") return null;
      for (let attempt = 0; attempt < 2; attempt += 1) {
        try {
          const hist = (await found.send("Page.getNavigationHistory", {})) as { currentIndex?: unknown; entries?: ReadonlyArray<{ id?: unknown }> };
          const idx = typeof hist?.currentIndex === "number" && Number.isSafeInteger(hist.currentIndex) ? hist.currentIndex : -1;
          const id = idx >= 0 && Array.isArray(hist.entries) ? hist.entries[idx]?.id : undefined;
          return typeof id === "number" && Number.isSafeInteger(id) ? id : null;
        } catch {
          if (attempt > 0 || found.isDestroyed() || found.isDevToolsOpened()) return null;
        }
      }
      return null;
    },

    async matchElementValue(
      tabId: string,
      backendNodeId: number,
      expectedValue: string,
      frameId?: string,
    ): Promise<{ readonly matches: boolean } | "redaction_refused" | "devtools_open" | "unavailable" | null> {
      const found = await sessionFor(tabId, frameId);
      if (found === null || typeof found === "string") return found;
      let objectId: string | null = null;
      try {
        objectId = await resolveNodeOrActiveObject(found, backendNodeId, "null");
        if (!objectId) return { matches: false };
        const fn = `function(expected) {${SENSITIVE_FIELD_PAGE_SOURCE}
          const el = this;
          if (!el) return false;
          if (goatSensitiveField(el)) return "redaction_refused";
          if (typeof el.value === "string") return el.value === expected;
          return ((el.textContent || "").trim()) === expected;
        }`;
        const response = (await found.send("Runtime.callFunctionOn", {
          objectId,
          functionDeclaration: fn,
          arguments: [{ value: expectedValue }],
          returnByValue: true,
        })) as { result?: { value?: unknown } };
        if (response.result?.value === "redaction_refused") return "redaction_refused";
        return { matches: response.result?.value === true };
      } catch {
        return mapSessionError(found);
      } finally {
        await RELEASE_OBJECT(found, objectId);
      }
    },

    async probeElementState(
      tabId: string,
      backendNodeId: number,
      frameId?: string,
    ): Promise<DomElementProbe | "devtools_open" | "unavailable" | null> {
      const found = await sessionFor(tabId, frameId);
      if (found === null || typeof found === "string") return found;
      let objectId: string | null = null;
      try {
        objectId = await resolveNodeOrActiveObject(found, backendNodeId, "null");
        if (!objectId) return { exists: false };
        const fn = `function() {${SENSITIVE_FIELD_PAGE_SOURCE}
          const el = this;
          if (!el || el.nodeType !== 1 || !el.isConnected) return { exists: false };
          const hashStr = (s) => {
            let h1 = 0x811c9dc5 >>> 0;
            let h2 = 0x01000193 >>> 0;
            for (let i = 0; i < s.length; i += 1) {
              const c = s.charCodeAt(i);
              h1 = Math.imul(h1 ^ c, 0x01000193) >>> 0;
              h2 = Math.imul(h2 ^ (c + i), 0x85ebca6b) >>> 0;
            }
            return h1.toString(16).padStart(8, "0") + h2.toString(16).padStart(8, "0");
          };
          const tag = (el.tagName || "").toUpperCase();
          const type = tag === "INPUT" ? (el.type || "text").toLowerCase() : "";
          const sensitive = goatSensitiveField(el);
          const states = [];
          if (el.disabled || el.getAttribute("aria-disabled") === "true") states.push("disabled");
          if (el.checked === true || el.getAttribute("aria-checked") === "true") states.push("checked");
          if (el.getAttribute("aria-selected") === "true" || el.selected === true) states.push("selected");
          if (el.getAttribute("aria-expanded") === "true") states.push("expanded");
          if (el.getAttribute("aria-pressed") === "true") states.push("pressed");
          if (el.ownerDocument && el.ownerDocument.activeElement === el) states.push("focused");
          const out = { exists: true, states };
          if (type === "checkbox" || type === "radio" || el.getAttribute("aria-checked") !== null) {
            out.checked = el.checked === true || el.getAttribute("aria-checked") === "true";
          }
          if (tag === "INPUT" || tag === "TEXTAREA") {
            const val = typeof el.value === "string" ? el.value : "";
            out.filled = val.length > 0;
            if (!sensitive) out.valueHash = hashStr(val);
          } else if (tag === "SELECT") {
            const sel = Array.from(el.options || []).filter((o) => o.selected).map((o) => String(o.index) + ":" + String(o.value));
            out.filled = sel.length > 0;
            if (!sensitive) out.selectedHash = hashStr(sel.join("|"));
          } else if (el.isContentEditable) {
            const txt = (el.textContent || "").trim();
            out.filled = txt.length > 0;
            if (!sensitive) out.textHash = hashStr(txt);
          } else if (!sensitive) {
            const txt = ((el.textContent || "").trim()).slice(0, 1024);
            const aria = el.getAttribute("aria-label") || "";
            out.textHash = hashStr(txt + "\\u0000" + aria);
          }
          return out;
        }`;
        const response = (await found.send("Runtime.callFunctionOn", {
          objectId,
          functionDeclaration: fn,
          arguments: [],
          returnByValue: true,
        })) as { result?: { value?: DomElementProbe } };
        const val = response.result?.value;
        if (!val || typeof val !== "object" || typeof val.exists !== "boolean") return { exists: false };
        const { selectedHash, textHash, valueHash, ...rest } = val;
        return {
          ...rest,
          ...(typeof selectedHash === "string" ? { selectedHash: keyedHash(tabId, "selected", selectedHash) } : {}),
          ...(typeof textHash === "string" ? { textHash: keyedHash(tabId, "text", textHash) } : {}),
          ...(typeof valueHash === "string" ? { valueHash: keyedHash(tabId, "value", valueHash) } : {}),
        };
      } catch {
        return mapSessionError(found);
      } finally {
        await RELEASE_OBJECT(found, objectId);
      }
    },

    async probeDraggableAtPoint(
      tabId: string,
      x: number,
      y: number,
      timeoutMs = 400,
    ): Promise<{ readonly draggable: boolean; readonly text: string } | "devtools_open" | "unavailable" | null> {
      const found = await sessionFor(tabId);
      if (found === null || typeof found === "string") return found;
      const boundedTimeout = Math.max(50, Math.min(1000, Math.floor(timeoutMs)));
      try {
        return await probeDraggableInIsolatedWorld((method, params) => found.send(method, params), x, y, boundedTimeout, DRAGGABLE_AT_POINT_SCRIPT);
      } catch {
        return mapSessionError(found);
      }
    },

    /** Read-only hit test before a click at point (top-level coordinates), in every document down to the target's. */
    async probeClickTarget(
      tabId: string,
      backendNodeId: number,
      opts: { readonly frameId?: string; readonly point?: { readonly x: number; readonly y: number } } = {},
    ): Promise<ClickTargetState | "devtools_open" | "unavailable" | null> {
      const top = await sessionFor(tabId);
      if (top === null || typeof top === "string") return top;
      try {
        return await probeClickTargetAcrossFrames(frameSendLookup(tabId), { backendNodeId, ...(opts.frameId !== undefined ? { frameId: opts.frameId } : {}) }, opts.point ?? null);
      } catch {
        return mapSessionError(top);
      }
    },

    /** Scrolls a target out from under a sticky bar of its own document; false when no such bar covers it. */
    async scrollClearOfSticky(tabId: string, backendNodeId: number, frameId?: string): Promise<boolean | "devtools_open" | "unavailable" | null> {
      const found = await sessionFor(tabId, frameId);
      if (found === null || typeof found === "string") return found;
      try {
        return await scrollClearOfStickyInIsolatedWorld(found.send, { backendNodeId, ...(frameId !== undefined ? { frameId } : {}) });
      } catch {
        return mapSessionError(found);
      }
    },
  };
}
