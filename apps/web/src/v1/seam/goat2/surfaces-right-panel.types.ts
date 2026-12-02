// @v1/surfaces/right-panel type declarations: lazy subpath for lifted v1 thread right panel (Files, Changes, Browser, Terminal, PRs, Side Chat, Agents).
import type { ComponentType, ReactNode } from "react";

export declare const V1ThreadRightPanel: ComponentType<{
  readonly threadId: string | null;
  /** The thread's workspace folder (terminal and files need one, as v1's active project). */
  readonly cwd: string | null;
  /** The row the panel shares with the chat column; caps the panel width (v1 workspaceLayoutElement). */
  readonly container: HTMLElement | null;
  /** The page of a side chat tab, by side thread id (P3-T's V1SideChatSurface); null when the thread offers no side chat. */
  readonly sideChat?: ((threadId: string) => ReactNode) | null;
  /** P3-T: closing side chat tabs archives their side chats (sideChat.useSideChats closeSideChats). */
  readonly onCloseSideChats?: (threadIds: readonly string[]) => void;
  /** P3-T: opens a side chat as a full thread (the tab menu's "Open as a full thread", P3-W). */
  readonly onOpenSideChatThread?: (threadId: string) => void;
  /** P3-W: the "+" menu's "New side chat" (P3-T's newSideChat); absent when the thread offers no side chat. */
  readonly onNewSideChat?: (() => void) | undefined;
  readonly newSideChatShortcut?: string | undefined;
  /** P3-W: the parent thread's card and the cards its shell reads, for a side chat tab's tooltip "Side N · <title> · <status>". */
  readonly sideChatParent?: {
    readonly card: import("@goat2/contracts-rs").ThreadCard;
    readonly cards: Readonly<Record<string, import("@goat2/contracts-rs").ThreadCard>>;
  } | null | undefined;
  /** P3-B: Ask in a Browser tab hands its page here (the thread's composer). Absent: no composer, Ask is hidden. */
  readonly onAsk?: ((page: { readonly url: string; readonly title: string }) => void) | undefined;
  readonly onOpenThread?: ((threadId: string) => void) | undefined;
  readonly agentsCount?: number | undefined;
  readonly agentsSurface?: ((selectedAgentKey: string | undefined, selectionRevision: number | undefined) => ReactNode) | undefined;
}>;
