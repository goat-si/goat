// P5-U: a GOAT 2 child card's state as v1 shows a delegated task's child (Sidebar.logic.ts:744-760 @916b5ccc1b2
// sidebarDelegatedChildState: attention / working / queued / finished), read through the same v1 shell the list uses.
// P3-A's SidebarOpenSubagent reads its status word from here.
import { sidebarDelegatedChildState, type SidebarDelegatedChildState } from "../../../components/Sidebar.logic.ts";
import { cardShell, type Goat2SidebarCard } from "./cardShell.ts";

export type { SidebarDelegatedChildState };

/** localNodeId: this machine's node id, as the sidebar's rows build their shells (cardShell). */
export function delegatedChildState(card: Goat2SidebarCard, cards: Readonly<Record<string, Goat2SidebarCard>>, localNodeId?: string | null): SidebarDelegatedChildState | null {
  const shell = cardShell(card, cards, localNodeId);
  return shell ? sidebarDelegatedChildState(shell) : null;
}
