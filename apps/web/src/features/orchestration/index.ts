// Feature: thread groups and the Live Orchestration Board (Part 15 P15-6, issue #5498). Other code imports this feature
// only through this file. What the entry bundle gets from it is the groups feed hook, the pure section helpers and the
// lazy wrappers; the sections, the row menu and the board load as their own chunks (lazy.ts, OrchestrationBoardHost.tsx).
export { useThreadGroups, currentThreadGroups, type ThreadGroupsSource } from "./useThreadGroups.ts";
export { projectSections, groupHoldsCard, type ThreadSection, type SectionCard } from "./sections.ts";
export { DeferredThreadGroupSections, loadThreadSectionMenu } from "./lazy.ts";
export type { ThreadGroupSectionsProps } from "./ThreadGroupSections.tsx";
export type { SectionCommandPort } from "./sectionMenu.ts";
export { openOrchestrationBoard, closeOrchestrationBoard } from "./boardState.ts";
export { OrchestrationBoardHost, preloadOrchestrationBoard } from "./OrchestrationBoardHost.tsx";
export type { BoardClient } from "./boardModel.ts";
