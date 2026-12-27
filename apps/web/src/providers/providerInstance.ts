// Small pieces every provider settings screen shares: which install phases are running, the full instance a settings write
// sends (set_provider_instance replaces the whole instance), and opening an outside link safely.
import { safeHttpUrl } from "../lib/safeHttpUrl.ts";
import type { ServerProviderEntry } from "./wire.ts";

export const INSTALLING: ReadonlySet<string> = new Set(["downloading", "extracting", "verifying"]);

export const wireInstance = (e: ServerProviderEntry, patch: Partial<{ enabled: boolean; displayName: string | null }>) => {
  const displayName = patch.displayName === undefined ? e.displayName : patch.displayName ?? undefined;
  return {
    instanceId: e.instanceId, driver: e.driver, enabled: patch.enabled ?? e.enabled,
    ...(displayName ? { displayName } : {}), ...(e.acpAgentId ? { acpAgentId: e.acpAgentId } : {}),
  };
};

/** Opens an http(s) sign-in or docs link in the system browser (desktop openExternal IPC, or window.open on web).
 * The wire's SignInUrl scheme check is case-insensitive, so this one is too. */
export function openUrl(url: string) {
  const safe = safeHttpUrl(url);
  if (!safe) return;
  const openExternal = typeof window !== "undefined" ? window.goat2Desktop?.openExternal : undefined;
  if (typeof openExternal === "function") {
    void openExternal(safe).catch(() => undefined);
    return;
  }
  window.open(safe, "_blank", "noopener,noreferrer");
}
