import * as Schema from "effect/Schema";
import { OrchestrationProjectShell } from "@goat2/contracts";
import { cardProjectLabel } from "@goat2/contracts-rs";
import type { EnvironmentProject } from "@goat2/client/runtime/state/models";
import { registerIdleReclaimer } from "../lib/idleMemoryReclaim.ts";
import { cardEnvironmentId, projectFolderOf, type Goat2SidebarCard } from "./cardShell.ts";

const decodeProject = Schema.decodeUnknownSync(Schema.toCodecJson(OrchestrationProjectShell));
const projectCache = new Map<string, EnvironmentProject>();
registerIdleReclaimer(({ reason }) => {
  if (reason !== "memory-watchdog" && reason !== "window-hidden" && globalThis.document?.visibilityState !== "hidden") return;
  projectCache.clear();
});
const projectCacheKey = (card: Goat2SidebarCard, title: string, cwd: string) => cardEnvironmentId(card) + "\n" + (projectFolderOf(card) || "goat2") + "\n" + title + "\n" + cwd;
export function projectOf(card: Goat2SidebarCard, title: string, cwd: string): EnvironmentProject {
  const envId = cardEnvironmentId(card);
  const folder = projectFolderOf(card) || "goat2";
  const cacheKey = projectCacheKey(card, title, cwd);
  const hit = projectCache.get(cacheKey);
  if (hit) return hit;
  const project = {
    ...decodeProject({ id: folder, title, workspaceRoot: cwd || "/", defaultModelSelection: null, scripts: [], createdAt: card.updatedAt, updatedAt: card.updatedAt }),
    environmentId: envId,
  };
  projectCache.set(cacheKey, project);
  if (projectCache.size > 2048) { const oldest = projectCache.keys().next().value; if (oldest !== undefined) projectCache.delete(oldest); }
  return project;
}

export function pruneProjectCache(cards: Readonly<Record<string, Goat2SidebarCard>>, noProject: string, cwd: (card: Goat2SidebarCard) => string) {
  if (projectCache.size === 0) return;
  const present = new Set<string>();
  for (const key in cards) {
    const card = cards[key];
    if (card !== undefined) present.add(projectCacheKey(card, cardProjectLabel(card) || noProject, cwd(card)));
  }
  for (const key of projectCache.keys()) if (!present.has(key)) projectCache.delete(key);
}
