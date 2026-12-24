// Feature: thread groups (Part 15 P15-6, issue #5498): what the sidebar's thread group sections and the Live Orchestration
// Board (apps/web/src/orchestration/, which renders them with the shell's i18n, icons and dialogs) build on: the host's
// groups feed for React, which threads a project's sections hold, the board's view of a group across machines, and which
// board is open. Other code imports this feature only through this file.
export { useThreadGroups, useKeptThreadGroups, currentThreadGroups, type ThreadGroupsSource } from "./useThreadGroups.ts";
export { projectSections, groupHoldsCard, memberRefOf, readCollapsedGroups, toggleCollapsedGroup, type ThreadSection, type SectionCard } from "./sections.ts";
export { boardView, forceStopRequest, formatCost, missingMembers, statusKey, stoppable, type BoardClient, type BoardMachine, type BoardMember, type BoardView } from "./boardModel.ts";
export { openOrchestrationBoard, closeOrchestrationBoard, useOrchestrationBoardGroup } from "./boardState.ts";
