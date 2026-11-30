// Category & item model for Wave 6-W2 Command Palette (Threads, Projects, Quick Actions, Settings).
import type { Project, ThreadCard } from "@goat2/contracts-rs";
import type { ThemeMode } from "@v1/surfaces";
import { SETTINGS_GROUPS, type SettingsSection } from "../settings/SettingsNav.tsx";
import { shortTime } from "../lib/format.ts";
import {
  mergeThreadSearchResults,
  normalizeSearchText,
  scoreFields,
  searchLocalThreads,
  type MergedThreadHit,
  type PaletteThreadSearchMatch,
} from "./search.ts";

export type PaletteCategoryId = "threads" | "projects" | "actions" | "settings";

export type PaletteIconKind =
  | "thread"
  | "bot"
  | "project"
  | "new-thread"
  | "sidebar"
  | "panel"
  | "diff"
  | "theme-system"
  | "theme-light"
  | "theme-dark"
  | "add-project"
  | "inbox"
  | "agents"
  | "providers"
  | "settings";

export interface PaletteItem {
  readonly id: string;
  readonly category: PaletteCategoryId;
  readonly icon: PaletteIconKind;
  readonly title: string;
  readonly subtitle?: string | null;
  readonly snippet?: string | null;
  readonly badge?: string | null;
  readonly trailing?: string | null;
  readonly shortcut?: string | null;
  readonly status?: string | null;
  readonly active?: boolean;
  readonly keywords: ReadonlyArray<string>;
  readonly score: number;
  readonly onSelect: () => void;
}

export interface PaletteGroup {
  readonly id: PaletteCategoryId;
  readonly label: string;
  readonly items: ReadonlyArray<PaletteItem>;
}

export interface BuildPaletteGroupsInput {
  readonly query: string;
  readonly cards: Readonly<Record<string, ThreadCard>>;
  readonly projects: ReadonlyArray<Project>;
  readonly remoteMatches: ReadonlyArray<PaletteThreadSearchMatch>;
  readonly theme: ThemeMode;
  readonly isMac: boolean;
  readonly now: Date;
  readonly onOpenThread: (threadId: string, messageId?: string) => void;
  readonly onOpenBot: (botId: string) => void;
  readonly onSelectProject: (project: Project) => void;
  readonly onNewThread: () => void;
  readonly onToggleSidebar: () => void;
  readonly onToggleRightPanel: () => void;
  readonly onToggleDiff: () => void;
  readonly onSetTheme: (mode: ThemeMode) => void;
  readonly onAddProject: () => void;
  readonly onOpenInbox: () => void;
  readonly onOpenAgents: () => void;
  readonly onOpenBots: () => void;
  readonly onOpenProviders: () => void;
  readonly onOpenSettings: (path: string) => void;
}

const LIVE_SETTINGS_SECTIONS: ReadonlyArray<{ readonly section: SettingsSection; readonly groupLabel: string }> =
  SETTINGS_GROUPS.flatMap((group) =>
    group.sections
      .filter((section) => section.live)
      .map((section) => ({ section, groupLabel: group.label })),
  );

function modShortcut(isMac: boolean, key: string): string {
  return isMac ? `⌘${key}` : `Ctrl+${key}`;
}

function threadSourceBadge(hit: MergedThreadHit): string | null {
  if (hit.archived) return "Archived";
  if (hit.source === "user_message") return "You";
  if (hit.source === "assistant_message") return "Reply";
  if (hit.status === "running") return "Running";
  if (hit.status === "needs_approval") return "Approval";
  if (hit.status === "needs_input") return "Input";
  if (hit.status === "failed") return "Failed";
  return null;
}

function filterAndRank(
  query: string,
  items: ReadonlyArray<Omit<PaletteItem, "score">>,
): PaletteItem[] {
  const norm = normalizeSearchText(query);
  if (!norm) {
    return items.map((item) => ({ ...item, score: 0 }));
  }
  const scored: PaletteItem[] = [];
  for (const item of items) {
    const score = scoreFields(norm, [
      { text: item.title, weight: 1.5 },
      { text: item.subtitle, weight: 1.0 },
      { text: item.keywords.join(" "), weight: 0.9 },
    ]);
    if (score !== null) {
      scored.push({ ...item, score });
    }
  }
  scored.sort((a, b) => b.score - a.score);
  return scored;
}

export function buildPaletteGroups(input: BuildPaletteGroupsInput): {
  readonly groups: ReadonlyArray<PaletteGroup>;
  readonly flatItems: ReadonlyArray<PaletteItem>;
} {
  const {
    query,
    cards,
    projects,
    remoteMatches,
    theme,
    isMac,
    now,
    onOpenThread,
    onOpenBot,
    onSelectProject,
    onNewThread,
    onToggleSidebar,
    onToggleRightPanel,
    onToggleDiff,
    onSetTheme,
    onAddProject,
    onOpenInbox,
    onOpenAgents,
    onOpenBots,
    onOpenProviders,
    onOpenSettings,
  } = input;

  const normQuery = normalizeSearchText(query);

  // 1. Threads (local fuzzy + live remote host search merged cleanly).
  const localHits = searchLocalThreads(cards, projects, query);
  const mergedHits = normQuery
    ? mergeThreadSearchResults(localHits, remoteMatches, cards, projects)
    : localHits;

  const threadItems: PaletteItem[] = mergedHits.map((hit) => {
    const subtitleParts: string[] = [];
    if (hit.projectName) subtitleParts.push(hit.projectName);
    if (hit.statusLabel && hit.status !== "idle") subtitleParts.push(hit.statusLabel);
    return {
      id: `thread:${hit.threadId}`,
      category: "threads",
      icon: hit.kind === "bot" ? "bot" : "thread",
      title: hit.title,
      subtitle: subtitleParts.length > 0 ? subtitleParts.join(" · ") : null,
      snippet: hit.snippet,
      badge: threadSourceBadge(hit),
      trailing: hit.updatedAt ? shortTime(hit.updatedAt, now) : null,
      status: hit.status,
      keywords: [hit.title, hit.projectName ?? "", hit.statusLabel],
      score: hit.score,
      onSelect: () => {
        if (hit.kind === "bot" && hit.botId) {
          onOpenBot(hit.botId);
        } else {
          onOpenThread(hit.threadId, hit.messageId ?? undefined);
        }
      },
    };
  });

  // 2. Projects (from host subscribe_projects feed).
  const liveProjects = projects.filter((p) => !p.deletedAt && (!p.archivedAt || normQuery.length > 0));
  const projectCandidates: Array<Omit<PaletteItem, "score">> = liveProjects.map((project) => ({
    id: `project:${project.id}`,
    category: "projects",
    icon: "project",
    title: project.title,
    subtitle: project.workspaceRoot,
    badge: project.archivedAt ? "Archived" : project.pinnedAt ? "Pinned" : null,
    trailing: "Project",
    keywords: ["project", "workspace", "folder", project.title, project.workspaceRoot],
    onSelect: () => onSelectProject(project),
  }));
  const projectItems = filterAndRank(query, projectCandidates).slice(0, normQuery ? 10 : 5);

  // 3. Quick Actions.
  const actionCandidates: Array<Omit<PaletteItem, "score">> = [
    {
      id: "action:new-thread",
      category: "actions",
      icon: "new-thread",
      title: "New thread",
      subtitle: "Start a fresh conversation",
      shortcut: modShortcut(isMac, "N"),
      keywords: ["new", "thread", "chat", "conversation", "compose", "create"],
      onSelect: onNewThread,
    },
    {
      id: "action:toggle-sidebar",
      category: "actions",
      icon: "sidebar",
      title: "Toggle sidebar",
      subtitle: "Show or hide the left sidebar",
      shortcut: modShortcut(isMac, "B"),
      keywords: ["sidebar", "navigation", "collapse", "expand", "toggle"],
      onSelect: onToggleSidebar,
    },
    {
      id: "action:toggle-right-panel",
      category: "actions",
      icon: "panel",
      title: "Toggle right panel",
      subtitle: "Show or hide the workspace right panel",
      shortcut: modShortcut(isMac, "\\"),
      keywords: ["right", "panel", "drawer", "inspector", "toggle"],
      onSelect: onToggleRightPanel,
    },
    {
      id: "action:toggle-diff",
      category: "actions",
      icon: "diff",
      title: "Toggle diff",
      subtitle: "Open or hide the Changes diff pane",
      shortcut: modShortcut(isMac, "D"),
      keywords: ["diff", "changes", "git", "review", "patch", "toggle"],
      onSelect: onToggleDiff,
    },
    {
      id: "action:add-project",
      category: "actions",
      icon: "add-project",
      title: "Add project",
      subtitle: "Open a local folder as a project",
      keywords: ["add", "project", "folder", "workspace", "repo", "repository", "open"],
      onSelect: onAddProject,
    },
    {
      id: "action:theme-system",
      category: "actions",
      icon: "theme-system",
      title: "Theme: System",
      subtitle: "Match your operating system appearance",
      badge: theme === "system" ? "Active" : null,
      active: theme === "system",
      keywords: ["theme", "appearance", "color", "mode", "system", "auto"],
      onSelect: () => onSetTheme("system"),
    },
    {
      id: "action:theme-light",
      category: "actions",
      icon: "theme-light",
      title: "Theme: Light",
      subtitle: "Switch to light appearance",
      badge: theme === "light" ? "Active" : null,
      active: theme === "light",
      keywords: ["theme", "appearance", "color", "mode", "light", "day"],
      onSelect: () => onSetTheme("light"),
    },
    {
      id: "action:theme-dark",
      category: "actions",
      icon: "theme-dark",
      title: "Theme: Dark",
      subtitle: "Switch to dark appearance",
      badge: theme === "dark" ? "Active" : null,
      active: theme === "dark",
      keywords: ["theme", "appearance", "color", "mode", "dark", "night"],
      onSelect: () => onSetTheme("dark"),
    },
    {
      id: "action:open-inbox",
      category: "actions",
      icon: "inbox",
      title: "Open Inbox",
      subtitle: "Review approvals and questions waiting on you",
      keywords: ["inbox", "decisions", "approvals", "waiting", "notifications"],
      onSelect: onOpenInbox,
    },
    {
      id: "action:open-agents",
      category: "actions",
      icon: "agents",
      title: "Open Agents & Fleet",
      subtitle: "View running agents and connected machines",
      keywords: ["agents", "fleet", "machines", "workers", "runs"],
      onSelect: onOpenAgents,
    },
    {
      id: "action:open-bots",
      category: "actions",
      icon: "bot",
      title: "Open Bots",
      subtitle: "Switch to GOAT Bots home",
      keywords: ["bots", "home", "goat", "assistant"],
      onSelect: onOpenBots,
    },
    {
      id: "action:open-providers",
      category: "actions",
      icon: "providers",
      title: "Open Providers",
      subtitle: "Configure models, API keys, and accounts",
      keywords: ["providers", "models", "openai", "claude", "codex", "accounts", "api"],
      onSelect: onOpenProviders,
    },
  ];
  const actionItems = filterAndRank(query, actionCandidates);

  // 4. Settings Jump (all live Settings sections).
  const settingsCandidates: Array<Omit<PaletteItem, "score">> = LIVE_SETTINGS_SECTIONS.map(
    ({ section, groupLabel }) => ({
      id: `settings:${section.path}`,
      category: "settings",
      icon: "settings",
      title: `Settings › ${section.label}`,
      subtitle: `${groupLabel} settings`,
      trailing: "Settings",
      keywords: ["settings", "preferences", section.label, groupLabel, section.path],
      onSelect: () => onOpenSettings(section.path),
    }),
  );
  const settingsItems = filterAndRank(query, settingsCandidates);

  const candidates: ReadonlyArray<PaletteGroup> = [
    { id: "threads", label: normQuery ? "Threads" : "Recent threads", items: threadItems },
    { id: "actions", label: "Quick actions", items: actionItems },
    { id: "projects", label: "Projects", items: projectItems },
    { id: "settings", label: "Settings", items: settingsItems },
  ];
  const rawGroups: PaletteGroup[] = candidates.filter((group) => group.items.length > 0);

  // When searching, surface the category with the strongest match first while preserving deterministic tie-breaking.
  const orderedGroups = normQuery
    ? [...rawGroups].sort((a, b) => {
        const scoreA = a.items[0]?.score ?? 0;
        const scoreB = b.items[0]?.score ?? 0;
        return scoreB - scoreA;
      })
    : rawGroups;

  const flatItems = orderedGroups.flatMap((group) => group.items);
  return { groups: orderedGroups, flatItems };
}
