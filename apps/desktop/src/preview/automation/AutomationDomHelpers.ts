// Internal CDP helpers for Manager.ts -> AutomationTabSource (Wave A-2): selector lookup, file upload,
// select option, text selection, and bounded expression evaluation. Every call runs through Manager.sessionFor,
// so DevTools refusal and live-guest checks apply identically to observe() and cdp().

export type DebuggerSend = (method: string, params?: Record<string, unknown>) => Promise<unknown>;

export interface LiveSession {
  readonly isDestroyed: () => boolean;
  readonly isDevToolsOpened: () => boolean;
  readonly send: DebuggerSend;
}

export type SessionLookup = (tabId: string) => Promise<LiveSession | "devtools_open" | "unavailable" | null>;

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

function mapSessionError(session: LiveSession): "devtools_open" | "unavailable" | null {
  if (session.isDestroyed()) return null;
  return session.isDevToolsOpened() ? "devtools_open" : "unavailable";
}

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
    ): Promise<"ok" | "field_mismatch" | "params_not_allowed" | "devtools_open" | "unavailable" | null> {
      const found = await sessionFor(tabId);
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
      opts: { readonly value?: string; readonly label?: string },
    ): Promise<"ok" | "field_mismatch" | "params_not_allowed" | "devtools_open" | "unavailable" | null> {
      const found = await sessionFor(tabId);
      if (found === null || typeof found === "string") return found;
      try {
        const described = (await found.send("DOM.describeNode", { backendNodeId })) as { node?: DescribedNode };
        if (described.node?.nodeName?.toUpperCase() !== "SELECT") return "field_mismatch";
        const resolved = (await found.send("DOM.resolveNode", { backendNodeId })) as { object?: { objectId?: string } };
        const objectId = resolved.object?.objectId;
        if (!objectId) return "unavailable";
        const fn = `function(targetValue, targetLabel) {
          if (!this || this.tagName !== "SELECT") return "mismatch";
          const options = Array.from(this.options || []);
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
          arguments: [{ value: opts.value ?? null }, { value: opts.label ?? null }],
          returnByValue: true,
        })) as { result?: { value?: unknown } };
        const outcome = response.result?.value;
        if (outcome === "ok") return "ok";
        if (outcome === "mismatch") return "field_mismatch";
        if (outcome === "not_found") return "params_not_allowed";
        return "unavailable";
      } catch {
        return mapSessionError(found);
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
      },
    ): Promise<"ok" | "params_not_allowed" | "devtools_open" | "unavailable" | null> {
      const found = await sessionFor(tabId);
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
    ): Promise<{ readonly value: unknown } | "devtools_open" | "unavailable" | "expired" | null> {
      const found = await sessionFor(tabId);
      if (found === null || typeof found === "string") return found;
      let timer: ReturnType<typeof setTimeout> | undefined;
      try {
        const evalPromise = found.send("Runtime.evaluate", {
          expression,
          returnByValue: true,
          awaitPromise: true,
          timeout: timeoutMs,
        }) as Promise<{ result?: { value?: unknown; type?: string }; exceptionDetails?: unknown }>;
        const timeoutPromise = new Promise<"timed_out">((resolve) => {
          timer = setTimeout(() => resolve("timed_out"), timeoutMs + 250);
        });
        const settled = await Promise.race([evalPromise, timeoutPromise]);
        if (settled === "timed_out") return "expired";
        if (settled.exceptionDetails !== undefined) return "unavailable";
        return { value: settled.result?.value ?? null };
      } catch {
        return mapSessionError(found);
      } finally {
        clearTimeout(timer);
      }
    },
  };
}
