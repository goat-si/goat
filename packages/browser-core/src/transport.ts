/**
 * Transport-agnostic TypeScript CDP session and tab lifecycle contracts shared across
 * Electron desktop automation and Chrome MV3 extension tooling.
 */

export type DetachReason =
  | "canceled_by_user"
  | "replaced_with_devtools"
  | "target_closed"
  | "transport_lost";

export interface CdpSessionTransport {
  send(method: string, params?: Record<string, unknown>, sessionId?: string): Promise<unknown>;
  onEvent(listener: (method: string, params: unknown, sessionId?: string) => void): () => void;
  onDetach(listener: (reason: DetachReason) => void): () => void;
  isDevToolsOpen(): boolean;
}

export interface TabLifecycleHost {
  getTabState(tabId: string): Promise<{
    url: string;
    title: string;
    phase: "idle" | "loading" | "loaded" | "failed";
    minimized: boolean;
    discarded: boolean;
    incognito: boolean;
  } | null>;
  answerJavaScriptDialog(
    tabId: string,
    answer: { accept: boolean; promptText?: string },
  ): Promise<boolean>;
  supportsBrowserLevelDownloads(): boolean;
  supportsDirectFilePaths(): Promise<boolean>;
}
