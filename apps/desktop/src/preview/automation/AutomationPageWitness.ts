// Runs the shared in-page wait and action witness scripts (@goat2/secret-redaction pageWitness.ts) in an isolated
// world of a tab's main frame, awaiting their promise. The world's context id is cached per tab and refreshed when
// a navigation destroyed it. Every call goes through Manager.sessionFor, so DevTools refusal applies here too.
import type { LiveSession, SessionLookup } from "./AutomationDomHelpers.ts";

const WORLD_NAME = "goat2-page-witness";

export type InPageRun = { readonly value: unknown } | "devtools_open" | "unavailable" | null;

function isStaleContextError(err: unknown): boolean {
  const msg = err instanceof Error ? err.message : String(err);
  return /Cannot find context|Execution context was destroyed|context with given id not found|Inspected target navigated or closed/i.test(msg);
}

export function createInPageRunner(sessionFor: SessionLookup): {
  runInPage(runtimeTabId: string, expression: string, timeoutMs: number): Promise<InPageRun>;
  invalidate(runtimeTabId: string): void;
} {
  const contexts = new Map<string, number>();
  const ensureContext = async (tabId: string, found: LiveSession): Promise<number> => {
    const cached = contexts.get(tabId);
    if (cached !== undefined) return cached;
    const tree = (await found.send("Page.getFrameTree", {})) as { frameTree?: { frame?: { id?: string } } } | null;
    const frameId = tree?.frameTree?.frame?.id;
    if (typeof frameId !== "string") throw new Error("Execution context was destroyed: no main frame");
    const world = (await found.send("Page.createIsolatedWorld", { frameId, worldName: WORLD_NAME, grantUniveralAccess: false })) as {
      executionContextId?: number;
    } | null;
    const contextId = world?.executionContextId;
    if (typeof contextId !== "number") throw new Error("Execution context was destroyed: no isolated world");
    contexts.set(tabId, contextId);
    return contextId;
  };
  return {
    invalidate(tabId) {
      contexts.delete(tabId);
    },
    async runInPage(tabId, expression, timeoutMs) {
      const found = await sessionFor(tabId);
      if (found === null || typeof found === "string") return found;
      for (let attempt = 0; attempt < 2; attempt += 1) {
        let timer: ReturnType<typeof setTimeout> | undefined;
        try {
          const contextId = await ensureContext(tabId, found);
          const timedOut = new Promise<"timeout">((resolve) => {
            timer = setTimeout(() => resolve("timeout"), Math.max(0, timeoutMs));
          });
          const evaluated = await Promise.race([
            found.send("Runtime.evaluate", { expression, contextId, awaitPromise: true, returnByValue: true }),
            timedOut,
          ]);
          if (evaluated === "timeout") return "unavailable";
          const reply = evaluated as { result?: { value?: unknown }; exceptionDetails?: { text?: string; exception?: { description?: string } } } | null;
          if (reply?.exceptionDetails) {
            const text = reply.exceptionDetails.exception?.description ?? reply.exceptionDetails.text ?? "";
            throw new Error(text);
          }
          return { value: reply?.result?.value };
        } catch (err) {
          contexts.delete(tabId);
          if (attempt === 0 && isStaleContextError(err)) continue;
          if (found.isDestroyed()) return null;
          return found.isDevToolsOpened() ? "devtools_open" : "unavailable";
        } finally {
          clearTimeout(timer);
        }
      }
      return "unavailable";
    },
  };
}
