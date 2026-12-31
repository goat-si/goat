import type { InstalledGoatApp, SidebarItem } from "./types.ts";

export function sidebarItems(input: unknown): SidebarItem[] | null {
  if (!Array.isArray(input) || input.length > 100) return null;
  const ids = new Set<string>();
  const result: SidebarItem[] = [];
  let bytes = 0;
  for (const item of input) {
    if (typeof item?.id !== "string" || !item.id.trim() || item.id.length > 128 || ids.has(item.id)
        || typeof item.title !== "string" || !item.title.trim() || item.title.length > 200
        || (item.subtitle !== undefined && (typeof item.subtitle !== "string" || item.subtitle.length > 300))
        || (item.timestamp !== undefined && (typeof item.timestamp !== "string" || item.timestamp.length > 32))
        || (item.badgeCount !== undefined && (!Number.isSafeInteger(item.badgeCount) || item.badgeCount < 0))
        || (item.active !== undefined && typeof item.active !== "boolean")
        || ![undefined, "neutral", "accent", "warn"].includes(item.dotColor)
        || ![undefined, "right_dock", "tab"].includes(item.openSlot)) return null;
    ids.add(item.id);
    const { id, title, subtitle, timestamp, badgeCount, active, dotColor, openSlot, payload } = item;
    try {
      const json = JSON.stringify({ id, title, subtitle, timestamp, badgeCount, active, dotColor, openSlot, payload });
      bytes += json.length;
      if (bytes > 65536) return null;
      result.push(JSON.parse(json));
    } catch { return null; }
  }
  return result;
}

export function sidebarDeclaration(app: InstalledGoatApp) {
  const spec = app.manifest.ui?.sidebar;
  if (spec?.mode === "micro_frame") {
    return typeof spec.entry === "string" && spec.entry.trim() ? spec : null;
  }
  return spec && typeof spec === "object" && (spec.mode === undefined || spec.mode === "declarative") ? spec : null;
}
