// The Settings sidebar (board 2O2I-3 rule: Settings configures, the rail operates; boards 1PBB-2 and siblings in the
// Settings frame): search, then the sections in the boards' groups. Icons are v1's Solar glyphs
// (components/settings/SettingsSidebarNav.tsx SETTINGS_SECTION_ICONS, lifted under src/v1). Providers, Bots,
// Notifications, General (tool-call visibility) and About are live; the other sections open a Planned page until GOAT 2 builds them.
import { useEffect, useRef, useState, type ComponentType } from "react";
import {
  ArchiveIcon, BellIcon, BlocksIcon, BotIcon, BrainIcon, CodeIcon, HardDriveIcon, InfoIcon, KeyboardIcon, MessageCircleIcon, MonitorIcon, PaletteIcon,
  ServerIcon, Settings2Icon, SnapShotIcon, FolderIcon,
} from "../v1/components/solar/index.tsx";
import { FAINT, INK, text } from "../providers/ui.tsx";
import { SETTINGS_ABOUT_PATH, SETTINGS_APPEARANCE_PATH, SETTINGS_ARCHIVED_PATH, SETTINGS_COMPUTER_USE_PATH, SETTINGS_DEVELOPER_PATH, SETTINGS_GENERAL_PATH, SETTINGS_GOAT_BOT_PATH, SETTINGS_INTEGRATIONS_PATH, SETTINGS_KEYBINDINGS_PATH, SETTINGS_MEMORY_PATH, SETTINGS_PROVIDERS_PATH, SETTINGS_PROJECTS_PATH, SETTINGS_STORAGE_PATH } from "./SettingsMode.tsx";

import { SETTINGS_PERMISSIONS_PATH, permissionsAvailable } from "./PermissionsPage.tsx";
import { isImeComposingEvent } from "../ui-state/ime.ts";

export interface SettingsSection { path: string; label: string; icon: ComponentType<{ size?: number }>; live: boolean }
export const SETTINGS_GROUPS: ReadonlyArray<{ label: string; sections: ReadonlyArray<SettingsSection> }> = [
  { label: "General", sections: [
    { path: SETTINGS_GENERAL_PATH, label: "General", icon: Settings2Icon, live: true },
    { path: SETTINGS_APPEARANCE_PATH, label: "Appearance", icon: PaletteIcon, live: true },
    { path: SETTINGS_COMPUTER_USE_PATH, label: "Computer use", icon: MonitorIcon, live: true },
    { path: SETTINGS_PERMISSIONS_PATH, label: "Permissions", icon: Settings2Icon, live: true },
    { path: "/settings/notifications", label: "Notifications", icon: BellIcon, live: true },
    { path: SETTINGS_KEYBINDINGS_PATH, label: "Shortcuts", icon: KeyboardIcon, live: true },
  ] },
  { label: "Agents", sections: [
    { path: SETTINGS_PROVIDERS_PATH, label: "Providers", icon: BotIcon, live: true },
    { path: SETTINGS_GOAT_BOT_PATH, label: "Bots", icon: MessageCircleIcon, live: true },
    { path: SETTINGS_INTEGRATIONS_PATH, label: "Skills & MCP", icon: BlocksIcon, live: true },
  ] },
  { label: "Machines", sections: [{ path: "/settings/machines", label: "Machines", icon: ServerIcon, live: true }] },
  { label: "Data", sections: [
    { path: SETTINGS_PROJECTS_PATH, label: "Projects", icon: FolderIcon, live: true },
    { path: SETTINGS_STORAGE_PATH, label: "Storage", icon: HardDriveIcon, live: true },
    { path: SETTINGS_MEMORY_PATH, label: "Memory", icon: BrainIcon, live: true },
    { path: SETTINGS_ARCHIVED_PATH, label: "Archived threads", icon: ArchiveIcon, live: true },
    { path: "/settings/snap-shot", label: "Snapshots", icon: SnapShotIcon, live: false },
  ] },
  { label: "Advanced", sections: [
    { path: SETTINGS_DEVELOPER_PATH, label: "Developer", icon: CodeIcon, live: true },
    { path: SETTINGS_ABOUT_PATH, label: "About", icon: InfoIcon, live: true },
  ] },
];
export const settingsSection = (path: string) => SETTINGS_GROUPS.flatMap((g) => g.sections).find((s) => s.path === path) ?? null;

export function SettingsNav({ path, onOpen }: { path: string; onOpen: (path: string) => void }) {
  const [query, setQuery] = useState("");
  const input = useRef<HTMLInputElement>(null);
  // "/" focuses the search, as the board's key hint says (not while typing elsewhere).
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (isImeComposingEvent(e)) return;
      const t = e.target as HTMLElement | null;
      if (e.key !== "/" || e.metaKey || e.ctrlKey || e.altKey || t?.closest("input, textarea, [contenteditable=true]")) return;
      e.preventDefault();
      input.current?.focus();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);
  const q = query.trim().toLowerCase();
  const groups = SETTINGS_GROUPS.map((g) => ({ ...g, sections: g.sections.filter((s) => (s.path !== SETTINGS_PERMISSIONS_PATH || permissionsAvailable()) && (!q || s.label.toLowerCase().includes(q) || g.label.toLowerCase().includes(q))) }))
    .filter((g) => g.sections.length > 0);
  return (
    <nav aria-label="Settings" data-settings-nav="" style={{ alignSelf: "stretch", backgroundColor: "var(--goat2-sidebar, #F7F7F7)", borderRight: "1px solid var(--goat2-border, #ECECEC)", boxSizing: "border-box", display: "flex", flexDirection: "column", flexShrink: 0, paddingBottom: 8, paddingInline: 8, paddingTop: 10, width: 256, minHeight: 0, overflow: "auto" }}>
      <label style={{ alignItems: "center", backgroundColor: "var(--goat2-input-bg, #EDEDED)", borderRadius: 8, display: "flex", flexShrink: 0, gap: 8, height: 32, paddingInline: 10 }}>
        <svg width="14" height="14" viewBox="0 0 24 24" aria-hidden="true"><circle cx="11" cy="11" r="7" fill="none" stroke={FAINT} strokeWidth="2" /><path d="m20 20-3.5-3.5" stroke={FAINT} strokeWidth="2" strokeLinecap="round" /></svg>
        <input ref={input} aria-label="Search settings" placeholder="Search settings" value={query} onChange={(e) => setQuery(e.target.value)}
          onKeyDown={(e) => { if (isImeComposingEvent(e)) return; if (e.key === "Escape") { setQuery(""); input.current?.blur(); } if (e.key === "Enter" && groups[0]) onOpen(groups[0].sections[0]!.path); }}
          style={{ all: "unset", flex: 1, minWidth: 0, fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 13, lineHeight: "16px", color: INK }} />
        <span aria-hidden="true" style={{ border: "1px solid var(--goat2-border-strong, #DADADA)", borderRadius: 4, paddingBlock: 1, paddingInline: 5, ...text(11, FAINT), lineHeight: "14px" }}>/</span>
      </label>
      <div style={{ display: "flex", flexDirection: "column", gap: 1 }}>
        {groups.map((g) => (
          <div key={g.label} role="group" aria-label={g.label} style={{ display: "flex", flexDirection: "column", gap: 1 }}>
            <div style={{ paddingBottom: 4, paddingInline: 8, paddingTop: 12, ...text(12, FAINT), lineHeight: "16px" }}>{g.label}</div>
            {g.sections.map((s) => {
              const on = s.path === path;
              const Icon = s.icon;
              return (
                <button key={s.path} type="button" aria-current={on ? "page" : undefined} onClick={() => onOpen(s.path)}
                  style={{ all: "unset", boxSizing: "border-box", alignItems: "center", borderRadius: 8, display: "flex", flexShrink: 0, gap: 10, height: 30, paddingInline: 8, cursor: "pointer", color: on ? INK : "var(--goat2-muted, #5D5D5D)",
                    ...(on ? { backgroundColor: "var(--goat2-row-selected, #EAEAEA)" } : {}) }}>
                  <Icon size={16} />
                  <span style={{ fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 13, lineHeight: "16px", color: on ? INK : "var(--goat2-ink-secondary, #3C3C3C)", ...(on ? { fontWeight: 500 } : {}) }}>{s.label}</span>
                </button>
              );
            })}
          </div>
        ))}
        {groups.length === 0 ? <div style={{ ...text(12, FAINT), padding: "12px 8px" }}>No setting matches.</div> : null}
      </div>
    </nav>
  );
}

