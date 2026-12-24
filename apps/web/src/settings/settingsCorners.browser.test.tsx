// The person's corner setting reaches the rows, buttons and fields of Settings, Routines and Memory, and the corners
// a person sees without that setting stay what they were (DESIGN.md §2.3).
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { page } from "vitest/browser";
import type { MemoryFileEntry } from "../host/memory.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { MemoryFileTree } from "./memory/MemoryFileTree.tsx";
import "./memory/memoryStyles.css";
import { getRoutinesCopy } from "./routines/copy.ts";
import { RoutineRowCard } from "./routines/RoutineRowCard.tsx";
import { RoutinesSidebar } from "./routines/RoutinesSidebar.tsx";
import type { RoutineEntry } from "./routines/types.ts";
import { SettingsNav } from "./SettingsNav.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const html = document.documentElement;
const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
  html.removeAttribute("data-corner-radius");
  setWebLocaleForTest(null);
});

const ROUTINE: RoutineEntry = {
  id: "morning",
  title: "Morning summary",
  prompt: "List what needs me today.",
  enabled: true,
  schedule: { type: "interval", everyMs: 1_800_000 },
  nextRunAt: "2026-12-18T10:15:00Z",
  lastRunAt: null,
  lastRunStatus: "never",
  lastRunError: null,
  lastRunThreadId: null,
  notificationPolicy: "important_updates",
  projectTitle: "goat",
  createdBy: "user",
  createdByThreadId: null,
  createdByThreadTitle: null,
  createdAt: "2026-12-10T09:00:00Z",
  boundThreadId: null,
};
const MEMORY_FILE: MemoryFileEntry = {
  path: "projects/plan.md",
  kind: "project",
  bytes: 4100,
  revision: "r",
  updatedAt: "2026-12-14T11:30:00Z",
  synced: true,
  virtualMerged: false,
  hasConflict: false,
  title: "Plan",
  subtitle: "goat",
  summary: "Release plan",
};
const none = () => {};
const ok = async () => ({ ok: true }) as const;

function mount(): HTMLElement {
  const host = document.createElement("div");
  host.dataset["settingsPage"] = "memory";
  document.body.append(host);
  const root = createRoot(host);
  cleanups.push(() => {
    act(() => root.unmount());
    host.remove();
  });
  act(() =>
    root.render(
      <>
        <SettingsNav path="/settings/general" onOpen={none} />
        <RoutinesSidebar routines={[ROUTINE]} filteredRoutines={[ROUTINE]} loadState={{ kind: "ready", routines: [ROUTINE] }}
          summary={{ total: 1, active: 1, paused: 0, failed: 0 }} statusFilter="all" searchQuery="" selectedRoutineId={ROUTINE.id}
          createOpen={false} canCreate onStatusFilterChange={none} onSearchQueryChange={none} onSelectRoutine={none}
          onNewRoutine={none} onClearFilters={none} onRetry={none} />
        <RoutineRowCard routine={ROUTINE} locale="en" copy={getRoutinesCopy("en")} onToggleEnabled={ok} onRunNow={ok} onDelete={ok}
          bots={[{ botId: "main", name: "GOAT", threadId: "thr_main" }]} onChangeBot={ok} />
        <MemoryFileTree files={[MEMORY_FILE]} selectedPath={MEMORY_FILE.path} loading={false} nowIso="2026-12-15T12:00:00Z"
          expandedFolders={new Set(["projects", "projects/"])} onToggleFolder={none} onSelectFile={none} />
      </>,
    ),
  );
  return host;
}

/** [sharp, normal, soft] corner in px. The middle value is the corner before the setting reached these surfaces. */
const CORNERS: Readonly<Record<string, readonly [string, readonly [number, number, number]]>> = {
  "selected Settings row": ['[data-settings-section][aria-current="page"]', [2, 8, 10]],
  "Settings search field": ["[data-settings-search-box]", [2, 8, 10]],
  "selected routine row": ['[data-routine-sidebar-item][aria-current="true"]', [2, 8, 10]],
  "routine button": ['[data-routine-row] [data-routine-btn="secondary"]', [2, 6, 8]],
  "routine field": ["[data-routine-bot-select]", [1, 7, 9]],
  "selected memory row": ['[data-memory-file-item][aria-current="true"]', [1, 7, 9]],
};

function corner(host: HTMLElement, selector: string, setting: "sharp" | "soft" | null): number {
  if (setting === null) html.removeAttribute("data-corner-radius");
  else html.setAttribute("data-corner-radius", setting);
  const node = host.querySelector<HTMLElement>(selector);
  if (node === null) throw new Error("not rendered: " + selector);
  return parseFloat(getComputedStyle(node).borderTopLeftRadius);
}

it("moves the corners of Settings, Routines and Memory with the corner setting", async () => {
  await page.viewport(1280, 900);
  setWebLocaleForTest("en");
  const host = mount();
  const seen: Record<string, readonly number[]> = {};
  for (const [name, [selector]] of Object.entries(CORNERS)) {
    seen[name] = [corner(host, selector, "sharp"), corner(host, selector, null), corner(host, selector, "soft")];
  }
  expect(seen).toEqual(Object.fromEntries(Object.entries(CORNERS).map(([name, [, corners]]) => [name, corners])));
});

it("keeps the project label fully round until the setting is sharp", async () => {
  await page.viewport(1280, 900);
  setWebLocaleForTest("en");
  const host = mount();
  const label = host.querySelector<HTMLElement>(".rt-project");
  const half = (label?.getBoundingClientRect().height ?? 0) / 2;
  expect(half).toBeGreaterThan(6);
  expect(corner(host, ".rt-project", null)).toBe(12);
  expect(corner(host, ".rt-project", null)).toBeGreaterThanOrEqual(half);
  expect(corner(host, ".rt-project", "sharp")).toBeLessThan(half);
  expect(corner(host, ".rt-project", "soft")).toBeGreaterThanOrEqual(half);
});
