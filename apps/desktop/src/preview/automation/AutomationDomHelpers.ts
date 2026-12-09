// Internal CDP helpers for Manager.ts -> AutomationTabSource (Wave A-2): selector lookup, file upload,
// select option, text selection, and bounded expression evaluation. Every call runs through Manager.sessionFor,
// so DevTools refusal and live-guest checks apply identically to observe() and cdp().

export type DebuggerSend = (method: string, params?: Record<string, unknown>) => Promise<unknown>;

export interface LiveSession {
  readonly isDestroyed: () => boolean;
  readonly isDevToolsOpened: () => boolean;
  readonly send: DebuggerSend;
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

const MAX_FETCH_BODY_BYTES = 256 * 1024;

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

const DRAG_PROBE_WORLD_NAME = "goat2-drag-probe";

/**
 * Runs in an isolated world: the HTML5 drag source under (x, y), walking into open shadow roots and back up
 * through shadow hosts to the nearest draggable="true" element. Its text is blanked when it is or holds a
 * password or card field. Only a boolean and at most 256 characters come back.
 */
export const DRAGGABLE_AT_POINT_SCRIPT = `function(x, y) {
  var el = document.elementFromPoint(x, y);
  for (var depth = 0; el && el.shadowRoot && depth < 32; depth++) {
    var inner = el.shadowRoot.elementFromPoint(x, y);
    if (!inner || inner === el) break;
    el = inner;
  }
  var node = el, source = null;
  for (var steps = 0; node && steps < 512; steps++) {
    if (node.nodeType === 1 && String(node.getAttribute("draggable") || "").toLowerCase() === "true") { source = node; break; }
    node = node.nodeType === 11 ? node.host : node.parentNode;
  }
  if (!source) return { draggable: false, text: "" };
  var sel = 'input[type="password"],input[autocomplete*="password"],input[autocomplete*="cc-"]';
  var sensitive = !!(source.matches(sel) || source.querySelector(sel));
  return { draggable: true, text: sensitive ? "" : String(source.textContent || "").trim().slice(0, 256) };
}`;

export function createAutomationDomHelpers(sessionFor: SessionLookup) {
  return {
    async querySelector(
      tabId: string,
      selector: string,
    ): Promise<{ readonly backendNodeId: number | null } | "devtools_open" | "unavailable" | null> {
      const found = await sessionFor(tabId);
      if (found === null || typeof found === "string") return found;
      try {
        const doc = (await found.send("DOM.getDocument", { depth: 0 })) as { root?: { nodeId?: number } };
        const rootNodeId = doc.root?.nodeId;
        if (typeof rootNodeId !== "number" || rootNodeId <= 0) return { backendNodeId: null };
        const match = (await found.send("DOM.querySelector", { nodeId: rootNodeId, selector })) as { nodeId?: number };
        if (typeof match.nodeId !== "number" || match.nodeId <= 0) return { backendNodeId: null };
        const described = (await found.send("DOM.describeNode", { nodeId: match.nodeId })) as { node?: DescribedNode };
        const backendNodeId = described.node?.backendNodeId;
        return { backendNodeId: typeof backendNodeId === "number" && backendNodeId > 0 ? backendNodeId : null };
      } catch {
        return mapSessionError(found);
      }
    },

    async uploadFiles(
      tabId: string,
      backendNodeId: number,
      files: ReadonlyArray<string>,
      frameId?: string,
    ): Promise<"ok" | "field_mismatch" | "params_not_allowed" | "devtools_open" | "unavailable" | null> {
      const found = await sessionFor(tabId, frameId);
      if (found === null || typeof found === "string") return found;
      try {
        const described = (await found.send("DOM.describeNode", { backendNodeId })) as { node?: DescribedNode };
        const node = described.node;
        const isFileInput =
          node?.nodeName?.toUpperCase() === "INPUT" && getAttr(node.attributes, "type")?.toLowerCase() === "file";
        if (!isFileInput) return "field_mismatch";
        if (getAttr(node.attributes, "disabled") !== null) return "field_mismatch";
        if (files.length > 1 && getAttr(node.attributes, "multiple") === null) return "params_not_allowed";
        await found.send("DOM.setFileInputFiles", { backendNodeId, files: [...files] });
        return "ok";
      } catch {
        return mapSessionError(found);
      }
    },

    async selectOption(
      tabId: string,
      backendNodeId: number,
      opts: { readonly value?: string; readonly label?: string; readonly values?: ReadonlyArray<string>; readonly frameId?: string },
    ): Promise<"ok" | "field_mismatch" | "params_not_allowed" | "devtools_open" | "unavailable" | null> {
      const found = await sessionFor(tabId, opts.frameId);
      if (found === null || typeof found === "string") return found;
      let objectId: string | null = null;
      try {
        const described = (await found.send("DOM.describeNode", { backendNodeId })) as { node?: DescribedNode };
        if (described.node?.nodeName?.toUpperCase() !== "SELECT") return "field_mismatch";
        const resolved = (await found.send("DOM.resolveNode", { backendNodeId })) as { object?: { objectId?: string } };
        objectId = resolved.object?.objectId ?? null;
        if (!objectId) return "unavailable";
        const fn = `function(targetValue, targetLabel, targetValues) {
          if (!this || this.tagName !== "SELECT") return "mismatch";
          const options = Array.from(this.options || []);
          const matchesWanted = (opt, wanted) => {
            if (opt.value === wanted) return true;
            const lbl = (opt.label || opt.textContent || "").trim();
            return lbl === wanted;
          };
          if (Array.isArray(targetValues)) {
            if (targetValues.length === 0) return "not_found";
            if (targetValues.length > 1 && !this.multiple) return "not_multiple";
            const matched = [];
            for (const wanted of targetValues) {
              const foundOpt = options.find((opt) => matchesWanted(opt, wanted));
              if (!foundOpt) return "not_found";
              matched.push(foundOpt);
            }
            if (this.multiple) {
              const matchedSet = new Set(matched);
              for (const opt of options) opt.selected = matchedSet.has(opt);
            } else {
              matched[0].selected = true;
              this.value = matched[0].value;
            }
            this.dispatchEvent(new Event("input", { bubbles: true }));
            this.dispatchEvent(new Event("change", { bubbles: true }));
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
          match.selected = true;
          this.value = match.value;
          this.dispatchEvent(new Event("input", { bubbles: true }));
          this.dispatchEvent(new Event("change", { bubbles: true }));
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
        })) as { result?: { value?: unknown } };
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
    ): Promise<"ok" | "params_not_allowed" | "devtools_open" | "unavailable" | null> {
      const found = await sessionFor(tabId, opts.frameId);
      if (found === null || typeof found === "string") return found;
      try {
        const resolved = (await found.send("DOM.resolveNode", { backendNodeId })) as { object?: { objectId?: string } };
        const objectId = resolved.object?.objectId;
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
            const found = findMatch(this.value);
            if (!found) return "not_found";
            if (typeof this.focus === "function") this.focus();
            const start = mode === "cursor_after" ? found.end : found.start;
            const end = mode === "cursor_before" ? found.start : found.end;
            this.setSelectionRange(start, end);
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
        return response.result?.value === "ok" ? "ok" : "params_not_allowed";
      } catch {
        return mapSessionError(found);
      }
    },

    async evaluateExpression(
      tabId: string,
      expression: string,
      timeoutMs: number,
    ): Promise<
      | { readonly value: unknown }
      | { readonly error: "evaluation_failed"; readonly syntaxError: boolean }
      | "devtools_open"
      | "unavailable"
      | "expired"
      | null
    > {
      const found = await sessionFor(tabId);
      if (found === null || typeof found === "string") return found;
      let timer: ReturnType<typeof setTimeout> | undefined;
      try {
        const evalPromise = found.send("Runtime.evaluate", {
          expression,
          returnByValue: true,
          awaitPromise: true,
          timeout: timeoutMs,
        }) as Promise<{
          result?: { value?: unknown; type?: string; className?: string };
          exceptionDetails?: {
            exception?: { className?: string };
            stackTrace?: { callFrames?: ReadonlyArray<unknown>; parent?: unknown };
            text?: string;
          };
        }>;
        const timeoutPromise = new Promise<"timed_out">((resolve) => {
          timer = setTimeout(() => resolve("timed_out"), timeoutMs + 250);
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
        const expr = `(async (targetUrl, maxBytes, ms) => {
          const controller = typeof AbortController === "function" ? new AbortController() : null;
          const timerId = setTimeout(() => { if (controller) controller.abort(); }, ms);
          let crossOrigin = false;
          try {
            crossOrigin = new URL(targetUrl, window.location.href).origin !== window.location.origin;
          } catch {}
          try {
            const res = await fetch(targetUrl, {
              method: "GET",
              credentials: "same-origin",
              redirect: "follow",
              ...(controller ? { signal: controller.signal } : {}),
            });
            const contentType = res.headers ? (res.headers.get("content-type") || "") : "";
            const rawContentLength = res.headers ? Number(res.headers.get("content-length") || "") : NaN;
            const isPdf = /^application\\/pdf(?:\\s*;|$)/i.test(contentType.trim());
            const decodeBytes = (bytes) => {
              if (!isPdf) return new TextDecoder("utf-8", { fatal: false }).decode(bytes);
              let out = "";
              for (let i = 0; i < bytes.byteLength; i += 8192) out += String.fromCharCode(...bytes.subarray(i, Math.min(bytes.byteLength, i + 8192)));
              return out;
            };
            let truncated = false; let rawText = ""; let byteLength = 0;
            if (res.body && typeof res.body.getReader === "function") {
              const reader = res.body.getReader(); const chunks = []; let total = 0;
              while (true) {
                const step = await reader.read();
                if (step.done) break;
                const chunk = step.value;
                if (total + chunk.byteLength > maxBytes) {
                  chunks.push(chunk.subarray(0, Math.max(0, maxBytes - total))); truncated = true;
                  try { await reader.cancel(); } catch {}
                  break;
                }
                chunks.push(chunk); total += chunk.byteLength;
              }
              const merged = new Uint8Array(chunks.reduce((acc, c) => acc + c.byteLength, 0));
              let off = 0; for (const c of chunks) { merged.set(c, off); off += c.byteLength; }
              byteLength = Number.isFinite(rawContentLength) && rawContentLength > 0 ? rawContentLength : merged.byteLength;
              rawText = decodeBytes(merged);
            } else {
              const buf = new Uint8Array(await res.arrayBuffer());
              byteLength = Number.isFinite(rawContentLength) && rawContentLength > 0 ? rawContentLength : buf.byteLength;
              truncated = buf.byteLength > maxBytes;
              rawText = decodeBytes(truncated ? buf.subarray(0, maxBytes) : buf);
            }
            return { kind: "ok", url: res.url || targetUrl, status: res.status, ok: res.ok, contentType, body: rawText, byteLength, truncated };
          } catch (err) {
            return { kind: "err", message: String(err && err.message ? err.message : err), crossOrigin };
          } finally {
            clearTimeout(timerId);
          }
        })(${JSON.stringify(parsedUrl.toString())}, ${MAX_FETCH_BODY_BYTES}, ${timeoutMs})`;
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
        const rawBody = typeof val["body"] === "string" ? val["body"] : "";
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
        const fn = `function(expected) {
          const el = this;
          if (!el) return false;
          const tag = (el.tagName || "").toUpperCase();
          const type = tag === "INPUT" ? (el.type || "text").toLowerCase() : "";
          const acTokens = (el.getAttribute ? (el.getAttribute("autocomplete") || "") : "").toLowerCase().trim().split(/\\s+/);
          const sensitiveAc = new Set(["one-time-code", "cc-csc", "cc-number", "current-password", "new-password"]);
          const rawMeta = [
            el.name || "",
            el.id || "",
            el.placeholder || "",
            el.getAttribute ? (el.getAttribute("aria-label") || "") : "",
          ].join(" ");
          const meta = rawMeta.replace(/([a-z0-9])([A-Z])/g, "$1 $2").replace(/([A-Z]+)([A-Z][a-z])/g, "$1 $2").toLowerCase();
          if (
            type === "password" ||
            acTokens.some((tok) => sensitiveAc.has(tok)) ||
            /password|passcode|(?:^|[^a-z0-9])pin(?:$|[^a-z0-9])|otp|totp|2fa|mfa|cvc|cvv|csc|security.?code|card.?num|cc.?num|\\bpan\\b|secret|token/.test(meta)
          ) {
            return "redaction_refused";
          }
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
        const fn = `function() {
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
          const ac = (el.getAttribute && (el.getAttribute("autocomplete") || "") || "").toLowerCase();
          const meta = ((el.name || "") + " " + (el.id || "")).toLowerCase();
          const sensitive =
            type === "password" ||
            ac.includes("password") ||
            ac.includes("cc-") ||
            ac === "one-time-code" ||
            /pass|secret|token|otp|cvv|cvc|ssn/.test(meta);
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
        return val && typeof val === "object" && typeof val.exists === "boolean" ? val : { exists: false };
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
        // An isolated world shares the DOM but none of the page's JavaScript: getters or methods the page
        // redefined on its own prototypes never run here. A page-world evaluate with throwOnSideEffect refuses
        // DOM operations such as elementFromPoint, so the probe could never answer there.
        const tree = (await found.send("Page.getFrameTree", {})) as { frameTree?: { frame?: { id?: unknown } } } | null;
        const frameId = tree?.frameTree?.frame?.id;
        if (typeof frameId !== "string" || frameId.length === 0) return "unavailable";
        const world = (await found.send("Page.createIsolatedWorld", { frameId, worldName: DRAG_PROBE_WORLD_NAME })) as {
          executionContextId?: unknown;
        } | null;
        if (typeof world?.executionContextId !== "number") return "unavailable";
        const response = (await found.send("Runtime.evaluate", {
          contextId: world.executionContextId,
          expression: `(${DRAGGABLE_AT_POINT_SCRIPT})(${Math.round(x)}, ${Math.round(y)})`,
          returnByValue: true,
          awaitPromise: false,
          silent: true,
          timeout: boundedTimeout,
        })) as { exceptionDetails?: unknown; result?: { value?: { draggable?: unknown; text?: unknown } } };
        if (response.exceptionDetails) return "unavailable";
        const val = response.result?.value;
        if (!val || typeof val !== "object" || val.draggable !== true) return { draggable: false, text: "" };
        return { draggable: true, text: typeof val.text === "string" ? val.text.slice(0, 256) : "" };
      } catch {
        return mapSessionError(found);
      }
    },

    async fillSecretField(
      tabId: string,
      backendNodeId: number | undefined,
      value: string,
      expectedOrigin: string,
      kind: "secret" | "one_time_code" = "secret",
    ): Promise<"ok" | "field_mismatch" | "origin_mismatch" | "devtools_open" | "unavailable" | null> {
      const found = await sessionFor(tabId);
      if (found === null || typeof found === "string") return found;
      let objectId: string | null = null;
      try {
        objectId = await resolveNodeOrActiveObject(found, backendNodeId, "document.activeElement");
        if (!objectId) return "field_mismatch";
        const fn = `function(secretVal, boundOrigin, fillKind) {
          const el = this;
          if (!el || el.nodeType !== 1) return "mismatch";
          const docOrigin = (el.ownerDocument && el.ownerDocument.defaultView && el.ownerDocument.defaultView.location)
            ? el.ownerDocument.defaultView.location.origin
            : window.location.origin;
          if (!docOrigin || docOrigin === "null" || docOrigin !== boundOrigin) return "origin_mismatch";
          if (el.disabled || el.readOnly) return "mismatch";
          const tag = (el.tagName || "").toUpperCase();
          if (tag !== "INPUT") return "mismatch";
          const type = (el.type || "text").toLowerCase();
          if (fillKind === "one_time_code") {
            const ac = (el.getAttribute("autocomplete") || "").toLowerCase();
            const im = (el.getAttribute("inputmode") || el.inputMode || "").toLowerCase();
            const meta = [el.name || "", el.id || "", el.placeholder || "", el.getAttribute("aria-label") || ""].join(" ");
            const maxLen = typeof el.maxLength === "number" ? el.maxLength : -1;
            const okOtp =
              type === "password" ||
              type === "tel" ||
              type === "number" ||
              ac === "one-time-code" ||
              im === "numeric" ||
              (type === "text" && (/otp|code|2fa|mfa|totp|pin|token|verif/i.test(meta) || (maxLen > 0 && maxLen <= 10)));
            if (!okOtp) return "mismatch";
          } else if (type !== "password") {
            return "mismatch";
          }
          if (typeof el.focus === "function") el.focus();
          const setter = Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, "value")?.set;
          if (setter) setter.call(el, secretVal);
          else el.value = secretVal;
          el.dispatchEvent(new Event("input", { bubbles: true }));
          el.dispatchEvent(new Event("change", { bubbles: true }));
          return "ok";
        }`;
        const response = (await found.send("Runtime.callFunctionOn", {
          objectId,
          functionDeclaration: fn,
          arguments: [{ value }, { value: expectedOrigin }, { value: kind }],
          returnByValue: true,
        })) as { result?: { value?: unknown } };
        const outcome = response.result?.value;
        if (outcome === "ok") return "ok";
        if (outcome === "origin_mismatch") return "origin_mismatch";
        return "field_mismatch";
      } catch {
        return mapSessionError(found);
      } finally {
        await RELEASE_OBJECT(found, objectId);
      }
    },

    async fillLoginFields(
      tabId: string,
      backendNodeId: number | undefined,
      credentials: { readonly username?: string; readonly password?: string },
      expectedOrigin: string,
    ): Promise<DomFillOutcome | "field_mismatch" | "origin_mismatch" | "devtools_open" | "unavailable" | null> {
      const found = await sessionFor(tabId);
      if (found === null || typeof found === "string") return found;
      let objectId: string | null = null;
      try {
        objectId = await resolveNodeOrActiveObject(found, backendNodeId, "document.activeElement || document.body");
        if (!objectId) return { delivery: "none", filledFields: [] };
        const fn = `function(username, password, boundOrigin, hasTarget) {
          const docOrigin = (this && this.ownerDocument && this.ownerDocument.defaultView && this.ownerDocument.defaultView.location)
            ? this.ownerDocument.defaultView.location.origin
            : window.location.origin;
          if (!docOrigin || docOrigin === "null" || docOrigin !== boundOrigin) return "origin_mismatch";
          const isInput = (el) => el && (el.tagName || "").toUpperCase() === "INPUT" && !el.disabled && !el.readOnly;
          const isPass = (el) => isInput(el) && (el.type || "").toLowerCase() === "password";
          if (hasTarget && this && this.nodeType === 1) {
            const tag = (this.tagName || "").toUpperCase();
            if (tag === "TEXTAREA" || this.isContentEditable) return "field_mismatch";
            if (password !== null && username === null && !isPass(this)) return "field_mismatch";
          }
          const scope = (this && typeof this.closest === "function" && this.closest("form")) || (this && this.ownerDocument) || document;
          const setVal = (el, val) => {
            if (typeof el.focus === "function") el.focus();
            const setter = Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, "value")?.set;
            if (setter) setter.call(el, val);
            else el.value = val;
            el.dispatchEvent(new Event("input", { bubbles: true }));
            el.dispatchEvent(new Event("change", { bubbles: true }));
          };
          const inputs = Array.from(scope.querySelectorAll("input")).filter(isInput);
          const passEl = isPass(this) ? this : (inputs.find(isPass) || null);
          if (password !== null && !passEl && username === null) return "field_mismatch";
          const userMeta = (i) => ((i.getAttribute("autocomplete") || "") + " " + (i.name || "") + " " + (i.id || "") + " " + (i.placeholder || "")).toLowerCase();
          const nonUserTypes = new Set(["password", "hidden", "submit", "button", "checkbox", "radio", "file", "reset", "image"]);
          let userEl = (isInput(this) && !nonUserTypes.has((this.type || "text").toLowerCase())) ? this : null;
          if (!userEl) {
            userEl = inputs.find((i) => !nonUserTypes.has((i.type || "text").toLowerCase()) && (
              (i.type || "").toLowerCase() === "email" ||
              /\\b(username|email|login|user|account|identifier)\\b/.test(userMeta(i))
            )) || null;
          }
          if (!userEl && passEl) {
            const passIdx = inputs.indexOf(passEl);
            for (let idx = passIdx - 1; idx >= 0; idx -= 1) {
              if (!nonUserTypes.has((inputs[idx].type || "text").toLowerCase())) { userEl = inputs[idx]; break; }
            }
          }
          const filled = [];
          const wantedCount = (username !== null ? 1 : 0) + (password !== null ? 1 : 0);
          if (username !== null && userEl) { setVal(userEl, username); filled.push("username"); }
          if (password !== null && passEl) { setVal(passEl, password); filled.push("password"); }
          const delivery = filled.length === 0 ? "none" : filled.length >= wantedCount ? "complete" : "partial";
          return { delivery, filledFields: filled };
        }`;
        const response = (await found.send("Runtime.callFunctionOn", {
          objectId,
          functionDeclaration: fn,
          arguments: [
            { value: credentials.username ?? null },
            { value: credentials.password ?? null },
            { value: expectedOrigin },
            { value: backendNodeId !== undefined },
          ],
          returnByValue: true,
        })) as { result?: { value?: unknown } };
        const rawVal = response.result?.value;
        if (rawVal === "origin_mismatch") return "origin_mismatch";
        if (rawVal === "field_mismatch") return "field_mismatch";
        const val = rawVal as { delivery?: unknown; filledFields?: unknown } | undefined;
        const delivery = val?.delivery === "complete" || val?.delivery === "partial" || val?.delivery === "none" ? val.delivery : "none";
        const filledFields = Array.isArray(val?.filledFields)
          ? val.filledFields.filter((f): f is string => typeof f === "string")
          : [];
        return { delivery, filledFields };
      } catch {
        return mapSessionError(found);
      } finally {
        await RELEASE_OBJECT(found, objectId);
      }
    },

    async fillCardFields(
      tabId: string,
      backendNodeId: number | undefined,
      card: { readonly number?: string; readonly expMonth?: string; readonly expYear?: string; readonly cvc?: string; readonly name?: string },
      expectedOrigin: string,
    ): Promise<DomFillOutcome | "field_mismatch" | "origin_mismatch" | "devtools_open" | "unavailable" | null> {
      const found = await sessionFor(tabId);
      if (found === null || typeof found === "string") return found;
      let objectId: string | null = null;
      try {
        objectId = await resolveNodeOrActiveObject(found, backendNodeId, "document.activeElement || document.body");
        if (!objectId) return { delivery: "none", filledFields: [] };
        const fn = `function(num, expMonth, expYear, cvc, name, boundOrigin, hasTarget) {
          const docOrigin = (this && this.ownerDocument && this.ownerDocument.defaultView && this.ownerDocument.defaultView.location)
            ? this.ownerDocument.defaultView.location.origin
            : window.location.origin;
          if (!docOrigin || docOrigin === "null" || docOrigin !== boundOrigin) return "origin_mismatch";
          if (hasTarget && this && this.nodeType === 1) {
            const tag = (this.tagName || "").toUpperCase();
            if (tag === "TEXTAREA" || this.isContentEditable) return "field_mismatch";
          }
          const scope = (this && typeof this.closest === "function" && this.closest("form")) || (this && this.ownerDocument) || document;
          const nonFillTypes = new Set(["hidden", "submit", "button", "checkbox", "radio", "file", "reset", "image"]);
          const isFillableInput = (el) =>
            el && el.nodeType === 1 && (el.tagName || "").toUpperCase() === "INPUT" && !el.disabled && !el.readOnly && !nonFillTypes.has((el.type || "text").toLowerCase());
          const controls = Array.from(scope.querySelectorAll("input")).filter(isFillableInput);
          const explicitInput = hasTarget && isFillableInput(this) ? this : null;
          const hasAc = (el, tok) => (el.getAttribute("autocomplete") || "").toLowerCase().trim().split(/\\s+/).includes(tok);
          const meta = (el) => [el.getAttribute("autocomplete") || "", el.name || "", el.id || "", el.placeholder || "", el.getAttribute("aria-label") || ""].join(" ").toLowerCase();
          const setControl = (el, val) => {
            if (typeof el.focus === "function") el.focus();
            const setter = Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, "value")?.set;
            if (setter) setter.call(el, val);
            else el.value = val;
            el.dispatchEvent(new Event("input", { bubbles: true }));
            el.dispatchEvent(new Event("change", { bubbles: true }));
            return true;
          };
          const used = new Set();
          const wanted = [num, expMonth, expYear, cvc, name].filter((v) => v !== null).length;
          const findField = (ac, regex) => {
            if (explicitInput && !used.has(explicitInput) && (hasAc(explicitInput, ac) || regex.test(meta(explicitInput)) || wanted === 1)) {
              used.add(explicitInput);
              return explicitInput;
            }
            const byAc = controls.find((el) => !used.has(el) && hasAc(el, ac));
            if (byAc) { used.add(byAc); return byAc; }
            const byMeta = controls.find((el) => !used.has(el) && regex.test(meta(el)));
            if (byMeta) { used.add(byMeta); return byMeta; }
            return null;
          };
          const filled = [];
          if (num !== null) {
            const el = findField("cc-number", /card.?num|cc.?num|cardnumber|\\bpan\\b/);
            if (el && setControl(el, num)) filled.push("number");
          }
          const monthEl = expMonth !== null ? findField("cc-exp-month", /exp.?month|cc.?month|\\bmonth\\b/) : null;
          const yearEl = expYear !== null ? findField("cc-exp-year", /exp.?year|cc.?year|\\byear\\b/) : null;
          if (monthEl && expMonth !== null && setControl(monthEl, expMonth)) filled.push("expMonth");
          if (yearEl && expYear !== null && setControl(yearEl, expYear)) filled.push("expYear");
          if (!monthEl && !yearEl && (expMonth !== null || expYear !== null)) {
            const expEl = findField("cc-exp", /cc.?exp|expir|mm\\s*\\/\\s*yy/);
            const mm = (expMonth || "").padStart(2, "0");
            const yy = (expYear || "").slice(-2);
            if (expEl && setControl(expEl, mm && yy ? mm + "/" + yy : (mm || yy))) {
              if (expMonth !== null) filled.push("expMonth");
              if (expYear !== null) filled.push("expYear");
            }
          }
          if (cvc !== null) {
            const el = findField("cc-csc", /cvc|cvv|csc|security.?code/);
            if (el && setControl(el, cvc)) filled.push("cvc");
          }
          if (name !== null) {
            const el = findField("cc-name", /card.?name|cardholder|name.?on.?card/);
            if (el && setControl(el, name)) filled.push("name");
          }
          const delivery = filled.length === 0 ? "none" : filled.length >= wanted ? "complete" : "partial";
          return { delivery, filledFields: filled };
        }`;
        const response = (await found.send("Runtime.callFunctionOn", {
          objectId,
          functionDeclaration: fn,
          arguments: [
            { value: card.number ?? null },
            { value: card.expMonth ?? null },
            { value: card.expYear ?? null },
            { value: card.cvc ?? null },
            { value: card.name ?? null },
            { value: expectedOrigin },
            { value: backendNodeId !== undefined },
          ],
          returnByValue: true,
        })) as { result?: { value?: unknown } };
        const rawVal = response.result?.value;
        if (rawVal === "origin_mismatch") return "origin_mismatch";
        if (rawVal === "field_mismatch") return "field_mismatch";
        const val = rawVal as { delivery?: unknown; filledFields?: unknown } | undefined;
        const delivery = val?.delivery === "complete" || val?.delivery === "partial" || val?.delivery === "none" ? val.delivery : "none";
        const filledFields = Array.isArray(val?.filledFields)
          ? val.filledFields.filter((f): f is string => typeof f === "string")
          : [];
        return { delivery, filledFields };
      } catch {
        return mapSessionError(found);
      } finally {
        await RELEASE_OBJECT(found, objectId);
      }
    },
  };
}
