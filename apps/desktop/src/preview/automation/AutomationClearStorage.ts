import type { AgentTabRef, AutomationReceipt } from "./AutomationPort.ts";
import { refusal } from "./AutomationPort.ts";
import type { InspectContext } from "./AutomationInspectActions.ts";
import { isUntouchableHost } from "./AutomationRoutes.ts";

export const STORAGE_KINDS = ["cookies", "local_storage", "session_storage", "indexed_db", "cache_storage", "service_workers"] as const;
export type StorageKind = typeof STORAGE_KINDS[number];
const kindsSet: ReadonlySet<unknown> = new Set(STORAGE_KINDS);
export function parseStorageKinds(raw: unknown): readonly StorageKind[] | null {
  if (raw === undefined) return [...STORAGE_KINDS];
  if (!Array.isArray(raw) || raw.length < 1 || raw.length > STORAGE_KINDS.length || new Set(raw).size !== raw.length || !raw.every((item) => kindsSet.has(item))) return null;
  return raw as StorageKind[];
}
const cdpKinds: Partial<Record<StorageKind, string>> = {
  cookies: "cookies", local_storage: "local_storage", indexed_db: "indexeddb", cache_storage: "cache_storage", service_workers: "service_workers",
};
export function createClearStorageAction(ctx: InspectContext) {
  return async (id: string, ref: AgentTabRef, kinds: readonly StorageKind[], options?: { readonly deadlineAt?: number }): Promise<{ receipt: AutomationReceipt; origin?: string }> => {
    const checked = ctx.live(ref);
    if ("kind" in checked) return { receipt: checked };
    const rawUrl = checked.state.navStatus.kind === "Idle" ? checked.tab.url : checked.state.navStatus.url;
    let origin: string;
    try {
      const url = new URL(rawUrl ?? "");
      if (url.protocol !== "http:" && url.protocol !== "https:") throw new Error("scheme");
      origin = url.origin;
    } catch { return { receipt: refusal("params_not_allowed", "Storage can only be cleared on an HTTP or HTTPS page.") }; }
    // Storage.clearDataForOrigin on an identity-provider or payment origin (or a parent domain of one) would sign the
    // person out there; routes leave the same hosts alone. The blocklist fails closed when it cannot load.
    if (await isUntouchableHost(origin)) return { receipt: refusal("blocked_host", "Storage is never cleared on identity-provider sign-in or payment origins.") };
    const session = await ctx.tabs.cdp(ref.tabId);
    if (session === "devtools_open") return { receipt: refusal("devtools_open", "DevTools holds this tab's debugger.") };
    if (session === null || session === "unavailable") return { receipt: refusal("unavailable", "The tab's debugger is unavailable.") };
    if (ctx.tabs.hasOpenDialog?.(ref.tabId)) return { receipt: refusal("unavailable", "A JavaScript dialog is open.") };
    const receipt = await ctx.effect(id, `clear_storage|${ref.tabId}|${origin}|${JSON.stringify(kinds)}`, ref, async () => {
      const current = ctx.live(ref);
      if ("kind" in current || ctx.tabs.hasOpenDialog?.(ref.tabId)) throw new Error("tab unavailable");
      const currentUrl = current.state.navStatus.kind === "Idle" ? current.tab.url : current.state.navStatus.url;
      if (new URL(currentUrl ?? "").origin !== origin) throw new Error("origin changed");
      if (kinds.includes("session_storage")) {
        const tree = await session.send("Page.getFrameTree", {}) as { frameTree?: { frame?: { id?: unknown } } };
        const frameId = tree.frameTree?.frame?.id;
        if (typeof frameId !== "string") throw new Error("main frame unavailable");
        const world = await session.send("Page.createIsolatedWorld", { frameId, worldName: "goat-clear-storage", grantUniveralAccess: false }) as { executionContextId?: unknown };
        if (typeof world.executionContextId !== "number") throw new Error("isolated world unavailable");
        const expression = `(() => { if (location.origin !== ${JSON.stringify(origin)}) throw new Error('origin changed'); sessionStorage.clear(); return true; })()`;
        const result = await session.send("Runtime.evaluate", { expression, contextId: world.executionContextId, returnByValue: true });
        if (!result || typeof result !== "object" || (result as { exceptionDetails?: unknown }).exceptionDetails !== undefined || (result as { result?: { value?: unknown } }).result?.value !== true) throw new Error("session storage clear failed");
      }
      const storageTypes = kinds.map((kind) => cdpKinds[kind]).filter((kind): kind is string => kind !== undefined).join(",");
      if (storageTypes) await session.send("Storage.clearDataForOrigin", { origin, storageTypes });
    }, options?.deadlineAt);
    return receipt.kind === "dispatched" ? { receipt, origin } : { receipt };
  };
}
