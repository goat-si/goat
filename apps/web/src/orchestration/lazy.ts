// Sidebar section surfaces and the host group menu register their orchestration strings on demand.
// The device-local row menu stays synchronous even without a host group feed.
import type { ComponentProps } from "react";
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
