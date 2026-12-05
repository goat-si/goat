// Seam for v1 apps/web/src/components/settings/SettingsPageLead.tsx (goat 916b5ccc1b2). v1 picks the lead from the
// router path (settingsNav.ts SETTINGS_PAGE_LEADS); GOAT 2's settings frame sets that path through the router seam.
// Markup and the first sentence of each text are v1's (settingsNav.ts:67-72, 89-93); the sentences about v1-only
// features (OpenCodex Home, the hub link, the "Runs on" environment picker) are dropped.
import { useLocation } from "@tanstack/react-router";

const LEADS: Readonly<Record<string, { readonly title: string; readonly text: string }>> = {
  "/settings/general": { title: "General", text: "Display, reading, diff, sidebar, links, composer, snooze, worktree, and confirmation defaults." },
  "/settings/appearance": { title: "Appearance", text: "Theme, contrast, reading width, typography, and motion for this device." },
  "/settings/developer": { title: "Developer", text: "Live connection state, build metadata, store counts, provider health, and redacted diagnostic snapshots." },
  "/settings/keybindings": { title: "Shortcuts", text: "Keyboard shortcuts for this app." },
  "/settings/providers": { title: "Providers", text: "The coding agents GOAT runs, with their accounts and models." },
  "/settings/storage": { title: "Storage", text: "Where worktrees live, when they are cleaned up, and artifacts and logs." },
  "/settings/goat-bot": { title: "GOAT Bot", text: "GOAT Bot answers your messages and starts work for you." },
  // v1 had no Devices page (its section sat under Integrations, settingsNav.ts:74-78); this lead is new.
  "/settings/devices": { title: "Devices", text: "Simulators on this machine, and whether agents may control them." },
};

export function SettingsPageLead() {
  const pathname = useLocation({ select: (location) => location.pathname });
  const lead = LEADS[pathname];
  if (!lead) return null;
  return (
    <>
      <h1 className="sr-only">{lead.title}</h1>
      <p className="max-w-[80ch] px-3 text-sm text-pretty text-muted-foreground sm:px-4">{lead.text}</p>
    </>
  );
}
