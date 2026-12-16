// Lazy chunks for optional sidebar groupings (Status, Flat, Archived) so default Activity/Projects first-frame JS stays lean.
import { deferredSurface } from "../deferredSurface.ts";
import type {
  ThreadSidebarArchivedViewProps,
  ThreadSidebarGroupedViewProps,
} from "./ThreadSidebarGroupedViews.tsx";

export const DeferredSidebarArchivedView = deferredSurface<ThreadSidebarArchivedViewProps>(
  () => import("./ThreadSidebarGroupedViews.tsx").then((m) => m.ThreadSidebarArchivedView),
  { reloadGuard: "sidebar-archived-view" },
);

export const DeferredSidebarStatusView = deferredSurface<ThreadSidebarGroupedViewProps>(
  () => import("./ThreadSidebarGroupedViews.tsx").then((m) => m.ThreadSidebarStatusView),
  { reloadGuard: "sidebar-status-view" },
);

export const DeferredSidebarFlatView = deferredSurface<ThreadSidebarGroupedViewProps>(
  () => import("./ThreadSidebarGroupedViews.tsx").then((m) => m.ThreadSidebarFlatView),
  { reloadGuard: "sidebar-flat-view" },
);
