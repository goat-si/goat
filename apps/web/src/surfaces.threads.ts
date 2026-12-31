// Threads route surfaces (P14-4b entry diet, devlog 2026-12-12-p14-4b-web-entry-bundle-diet): the lifted pieces only the
// threads screen draws (threads/ThreadMode.tsx and threads/thread-mode/*): the thread sidebar, the started thread's
// canvas with its details card, the new thread's canvas, hero and toolbar, and the side chat. main.tsx never imports
// this file (entryIsolation.ts), so they ride the threads route chunk, which main.tsx loads before the first render of a
// threads start (app/workspaceRoutes.tsx): that first frame draws them as before, and a bots start no longer parses them.
import type * as Api from "./surfaces.types.ts";
import { lazy } from "react";
import { V1StartedThreadCanvas as StartedThreadCanvas, V1StartedThreadDetailsProvider as StartedThreadDetailsProvider, V1ThreadDetailsPopover as ThreadDetailsPopover } from "./details/V1ThreadDetailsPopover.tsx";
import { V1SideChatCloseConfirm as SideChatCloseConfirm, V1SideChatSurface as SideChatSurface, V1SideChatToggle as SideChatToggle } from "./sideChat/V1SideChatSurface.tsx";
import { prepareThreadShells as prepareShells } from "./sidebar/cardShell.ts";
import { ThreadSidebarHeader as SidebarHeader } from "./sidebar/ThreadSidebarHeader.tsx";
import { ThreadSidebarList as SidebarList } from "./sidebar/ThreadSidebarList.tsx";
import { ThreadHeaderBreadcrumb as HeaderBreadcrumb } from "./ThreadHeaderBreadcrumb.tsx";

export const prepareThreadShells: typeof Api.prepareThreadShells = prepareShells;
export const ThreadHeaderBreadcrumb: typeof Api.ThreadHeaderBreadcrumb = HeaderBreadcrumb;
export const ThreadSidebarList: typeof Api.ThreadSidebarList = SidebarList;
export const ThreadSidebarHeader: typeof Api.ThreadSidebarHeader = SidebarHeader;
export { SidebarOrganizeProvider } from "./sidebar/SidebarOrganizePopover.tsx";
export { NewThreadHero, NewThreadToolbar, sideChat, useNewThreadTarget } from "./surfaces.threadColumn.ts";
export { NewThreadCanvas } from "./NewThreadCanvas.tsx";
export { NewThreadDetailsToggle } from "./NewThreadDetailsToggle.tsx";
export const V1SideChatSurface: typeof Api.V1SideChatSurface = SideChatSurface;
export const V1SideChatToggle: typeof Api.V1SideChatToggle = SideChatToggle;
export const V1SideChatCloseConfirm: typeof Api.V1SideChatCloseConfirm = SideChatCloseConfirm;
export const V1StartedThreadCanvas: typeof Api.V1StartedThreadCanvas = StartedThreadCanvas;
export const V1StartedThreadDetailsProvider: typeof Api.V1StartedThreadDetailsProvider = StartedThreadDetailsProvider;
export const V1ThreadDetailsPopover: typeof Api.V1ThreadDetailsPopover = ThreadDetailsPopover;
export const V1AgentsDetailsSection: typeof Api.V1AgentsDetailsSection = lazy(() =>
  import("./agents/V1AgentsDetailsSection.tsx").then(m => ({ default: m.V1AgentsDetailsSection })));
