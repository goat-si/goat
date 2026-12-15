// The parts of the feature the sidebar mounts or opens, as their own chunks: the thread group sections and their row menu
// load with their strings (../../i18n/groups/orchestration.ts) only when a project shows a section or a row menu opens on
// a host that keeps groups, so the entry bundle carries none of them.
import { type ComponentProps } from "react";
import type { TopSectionList, TopSectionDialogProps } from "../sidebar/TopSectionList.tsx";
import { deferredSurface } from "../deferredSurface.ts";
import type { ThreadGroupSectionsProps } from "./ThreadGroupSections.tsx";

/** The sidebar's sections of one project. A chunk that fails to load shows nothing (the threads stay in the project's list). */
export const DeferredThreadGroupSections = deferredSurface<ThreadGroupSectionsProps>(
  () => import("./ThreadGroupSections.tsx").then((m) => m.ThreadGroupSections),
  { failed: () => null },
);

/** "Move to section" for a thread row's menu. */
export function loadThreadSectionMenu(): Promise<typeof import("./sectionMenu.ts")> {
  return import("./sectionMenu.ts");
}

export const DeferredTopSectionList = deferredSurface<ComponentProps<typeof TopSectionList>>(
  () => import("../sidebar/TopSectionList.tsx").then(m => m.TopSectionList),
  { reloadGuard: "sidebar-top-sections" },
);

export const DeferredTopSectionDialog = deferredSurface<TopSectionDialogProps>(
  () => import("../sidebar/TopSectionList.tsx").then(m => m.TopSectionDialog),
  { reloadGuard: "sidebar-top-section-dialog" },
);
