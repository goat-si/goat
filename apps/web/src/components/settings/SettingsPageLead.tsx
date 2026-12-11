// Seam for v1 apps/web/src/components/settings/SettingsPageLead.tsx (goat 916b5ccc1b2). v1 picks the lead from the
// router path (settingsNav.ts SETTINGS_PAGE_LEADS); GOAT 2's settings frame sets that path through the router seam.
// Markup and the first sentence of each text are v1's (settingsNav.ts:67-72, 89-93); the sentences about v1-only
// features (OpenCodex Home, the hub link, the "Runs on" environment picker) are dropped. v1 translated the leads
// (msg()); here they come from the GOAT 2 web catalog (settings.lead.*, goat2_p6_i18n_web).
import { useLocation } from "~/npm-shims/tanstack-react-router.tsx";

import { useWebT, type WebTranslationKey } from "../../i18n/index.ts";

const LEADS: Readonly<Record<string, { readonly title: WebTranslationKey; readonly text: WebTranslationKey }>> = {
  "/settings/general": { title: "settings.section.general", text: "settings.lead.general" },
  "/settings/appearance": { title: "settings.section.appearance", text: "settings.lead.appearance" },
  "/settings/notifications": { title: "settings.section.notifications", text: "settings.lead.notifications" },
  "/settings/integrations": { title: "settings.section.skillsMcp", text: "settings.lead.integrations" },
  "/settings/skills-mcp": { title: "settings.section.skillsMcp", text: "settings.lead.integrations" },
  "/settings/developer": { title: "settings.section.developer", text: "settings.lead.developer" },
  "/settings/about": { title: "settings.section.about", text: "settings.lead.about" },
  "/settings/keybindings": { title: "settings.section.shortcuts", text: "settings.lead.keybindings" },
  "/settings/providers": { title: "settings.section.providers", text: "settings.lead.providers" },
  "/settings/storage": { title: "settings.section.storage", text: "settings.lead.storage" },
  "/settings/goat-bot": { title: "settings.lead.goatBotTitle", text: "settings.lead.goatBot" },
  "/settings/bots-channels": { title: "settings.section.botsChannels", text: "settings.lead.botsChannels" },
  "/settings/projects-git": { title: "settings.section.projectsGit", text: "settings.lead.projectsGit" },
  "/settings/memory-storage": { title: "settings.section.memoryStorage", text: "settings.lead.memoryStorage" },
  "/settings/security-system": { title: "settings.section.securitySystem", text: "settings.lead.securitySystem" },
  "/settings/browser": { title: "settings.section.browser", text: "settings.lead.browser" },
  // v1 had no Devices page (its section sat under Integrations, settingsNav.ts:74-78); this lead is new.
  "/settings/devices": { title: "settings.section.phoneDevices", text: "settings.lead.devices" },
};

export function SettingsPageLead() {
  const t = useWebT();
  const pathname = useLocation({ select: (location) => location.pathname });
  const lead = LEADS[pathname];
  if (!lead) return null;
  return (
    <>
      <h1 className="sr-only">{t(lead.title)}</h1>
      <p className="max-w-[80ch] px-3 text-sm text-pretty text-muted-foreground sm:px-4">{t(lead.text)}</p>
    </>
  );
}
