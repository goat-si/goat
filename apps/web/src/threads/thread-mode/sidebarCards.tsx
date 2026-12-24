// The threads sidebar list with its own cards subscription (split from ThreadMode.tsx).
import { projectDisplayTitle } from "@goat2/contracts-rs";
import { useState, type ComponentProps } from "react";
import { jobCallbacks } from "../../external-jobs/jobCallbacks.ts";
import { createJobCards } from "../../external-jobs/jobCards.ts";
import { useJobs } from "../../external-jobs/jobsStore.ts";
import { useLaunchPages } from "../../sidebar/heldLaunches.ts";
import { useTopSections } from "../../sidebar/topSections.ts";
import { useThreadSidebarSearch } from "../../sidebar/ThreadSidebarHeader.tsx";
import { useClient } from "../../host/HostProvider.tsx";
import { SidebarCardsFlushContext, SidebarFoldedKeysContext, useSidebarCards } from "../useSidebarCards.ts";
import type { UiState } from "../../ui-state/uiState.ts";
import { useLocalNodeId } from "../../fleet/fleetSnapshot.ts";
import { ThreadSidebarList } from "../../surfaces.threads.ts";

// Project titles by id for the bot fold's rows, one map per projects feed.
const projectNameMaps = new WeakMap<ReadonlyArray<{ id: string; title: string; workspaceRoot: string }>, Readonly<Record<string, string>>>();
export function projectNamesOf(projects: ReadonlyArray<{ id: string; title: string; workspaceRoot: string }>): Readonly<Record<string, string>> {
  let names = projectNameMaps.get(projects);
  if (!names) { names = Object.fromEntries(projects.map((p) => [p.id, projectDisplayTitle(p)])); projectNameMaps.set(projects, names); }
  return names;
}

/** The four ui fields the list projection reads (ListReadState), absent ones left out as in UiState. */
function listReadState(readPositions: UiState["readPositions"], firstSeenAnswers: UiState["firstSeenAnswers"], hostReadState: UiState["hostReadState"], threadId: UiState["threadId"]): Pick<UiState, "readPositions" | "firstSeenAnswers" | "hostReadState" | "threadId"> {
  return {
    ...(readPositions !== undefined ? { readPositions } : {}),
    ...(firstSeenAnswers !== undefined ? { firstSeenAnswers } : {}),
    ...(hostReadState !== undefined ? { hostReadState } : {}),
    threadId,
  };
}

/** The sidebar list with its own cards subscription (PERF-P0-05): a card change re-renders the list, not ThreadMode. */
export function ThreadSidebarCards({ ui, manualUnread, showBotConversations, botFoldKeys, ...props }: Omit<ComponentProps<typeof ThreadSidebarList>, "cards"> & { ui: UiState; manualUnread: ReadonlySet<string>; showBotConversations: boolean; botFoldKeys: ReadonlySet<string> }) {
  // GOAT 1 quiet shells (quietCards.ts): a running thread's routine frame keeps the cards the sidebar has.
  const client = useClient();
  // This machine's node id: the bot lineage walk never takes another machine's launcher for a same-id thread here.
  const localNodeId = useLocalNodeId();
  const visualInputs: unknown[] = [ui.readPositions, ui.firstSeenAnswers, ui.hostReadState, ui.threadId, manualUnread, showBotConversations, botFoldKeys, localNodeId];
  for (const [key, value] of Object.entries(props)) {
    if (typeof value !== "function") visualInputs.push(key, value);
  }
  const { cards, flush, setFolded, project } = useSidebarCards(client, visualInputs);
  // Read state is decided on the live cards whenever the list is derived (a read mark, a non-quiet frame).
  // The projection reads only these four fields of ui (ListReadState), so other ui changes keep the derived list.
  const { readPositions, firstSeenAnswers, hostReadState, threadId } = ui;
  const listCards = project(cards, listReadState(readPositions, firstSeenAnswers, hostReadState, threadId), manualUnread, showBotConversations, client.getSnapshot().state.cards, botFoldKeys, localNodeId);
  const [placeJobs] = useState(createJobCards);
  const rows = placeJobs(listCards, useJobs(client), { openThreadId: threadId, searching: useThreadSidebarSearch().query.trim().length > 0, sections: useTopSections().sections, held: useLaunchPages(client.projectPages) });
  return <SidebarCardsFlushContext.Provider value={flush}><SidebarFoldedKeysContext.Provider value={setFolded}><ThreadSidebarList cards={rows} {...props} {...jobCallbacks(client, props)} /></SidebarFoldedKeysContext.Provider></SidebarCardsFlushContext.Provider>;
}
