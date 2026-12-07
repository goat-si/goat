import type { ServerProviderEntry } from "../providers/wire.ts";

const primary = ["claudeAgent", "codex", "antigravity"] as const;
export type WelcomeRow = { driver: string; entry?: ServerProviderEntry | undefined };
export function welcomeRows(entries: readonly ServerProviderEntry[]): WelcomeRow[] {
  const rank = (entry: ServerProviderEntry) => {
    const status = welcomeStatus(entry);
    return status === "connected" ? 4 : status === "connect" ? 3 : entry.probe.installed && entry.probe.status !== "disabled" ? 2 : status === "install" ? 1 : 0;
  };
  const rows: WelcomeRow[] = primary.map(driver => ({ driver, entry: entries.filter(e => e.driver === driver).reduce<ServerProviderEntry | undefined>((best, e) => !best || rank(e) > rank(best) ? e : best, undefined) }));
  const used = new Set(rows.map(row => row.entry?.instanceId));
  return rows.concat(entries.filter(e => e.probe.installed && !used.has(e.instanceId)).map(entry => ({ driver: entry.driver, entry })));
}
export function welcomeStatus(entry: ServerProviderEntry | undefined): "checking" | "connected" | "connect" | "install" | "unknown" {
  if (!entry) return "checking";
  const p = entry.probe;
  // Off: unknown, unless the host switched a built-in off because it is not installed here (issue 4258).
  if (p.status === "disabled") return !p.installed && p.cli === "missing" ? "install" : "unknown";
  // Antigravity's probe emits no cli value; installed:false/error is its missing-runtime resolve result.
  const antigravityMissing = entry.driver === "antigravity" && !p.installed && p.status === "error" && p.cli == null;
  if (p.cli === "missing" || antigravityMissing) return "install";
  if (p.installed && p.auth.status === "unauthenticated") return "connect";
  if (p.status === "error" || (p.status === "warning" && p.auth.status === "unknown")) return "unknown";
  if (!p.installed) return "install";
  if (p.auth.status === "authenticated") return "connected";
  return "unknown";
}
