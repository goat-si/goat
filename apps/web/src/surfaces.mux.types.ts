// surfaces.ts declarations of the multiplexer seam (mux/muxSeam.tsx, Part 7 P1-26 MUX-2).
import type { ComponentType } from "react";

export declare const MUX_THREAD_DROP_EVENT: string;
export declare function muxThreadDropTargetProps(): Readonly<Record<string, string>>;
export declare function useThreadDragPoint(): { readonly x: number; readonly y: number; readonly title: string } | null;
export declare function useActiveTerminalThreadIds(): ReadonlySet<string>;
export declare function useDrawerTerminalThreadIds(): ReadonlyArray<string>;
export interface MuxTerminalRow {
  readonly threadId: string;
  readonly terminalId: string;
  readonly label: string;
  readonly cwd: string;
  readonly live: boolean;
  readonly shell: string | null;
  readonly hostTitle: string;
}
export interface MuxTerminalRows {
  readonly rows: ReadonlyArray<MuxTerminalRow>;
  readonly listed: ReadonlySet<string>;
}
export declare function useMuxTerminalRows(threadIds: ReadonlyArray<string>): MuxTerminalRows;
export declare function useMuxTerminalFolder(threadId: string | null, cwd: string | null): string | null;
export declare function launchMuxTerminal(client: import("./host/client").HostClient, threadId: string, folder: string): Promise<{ readonly terminalId: string; readonly cwd: string } | null>;
export declare function openTerminalInDrawer(threadId: string, terminalId: string): void;
export declare const MuxTerminalPane: ComponentType<{ readonly standalone?: boolean; readonly threadId: string; readonly terminalId: string; readonly cwd: string; readonly visible: boolean; readonly onSplitPane?: ((zone: "right" | "bottom") => void) | undefined; readonly onNewTerminal?: (() => void) | undefined }>;

// MUX-3: terminal lifecycle, Needs-you and the chat bridge (seam goat2/terminal/terminalRuntime.ts, terminalSurfaces.ts).
export interface TerminalRuntime {
  readonly status: "starting" | "running" | "exited" | "error";
  readonly everLive: boolean;
  readonly cwd: import("@goat2/client").TerminalCwdState;
  readonly oscTitle: string | null;
  readonly manualTitle: string | null;
  readonly lastActivityAt: number | null;
  readonly exitCode: number | null;
  readonly signal: number | null;
  readonly commandRunning: boolean;
  readonly needsYou: { readonly reason: import("@goat2/client").NeedsYouReason; readonly text: string; readonly at: number } | null;
  readonly muted: boolean;
}
export interface TerminalNeedsYouEvent {
  readonly threadId: string;
  readonly terminalId: string;
  readonly reason: import("@goat2/client").NeedsYouReason;
  readonly text: string;
  readonly at: number;
}
export interface TerminalSurfaceHandle {
  readonly element: HTMLElement;
  isAtBottom(): boolean;
  scrollToBottom(): void;
  hasSelection(): boolean;
  getSelection(): string;
  sendInput(data: string, requireBracketedPaste?: boolean): boolean;
  setInputBlocked(blocked: boolean): void;
  isBracketedPaste(): boolean;
  focus(): void;
  onOutput(listener: () => void): () => void;
}
export type MuxTerminalLaunch =
  | { readonly ok: true; readonly terminalId: string; readonly cwd: string }
  | { readonly ok: false; readonly error: string | null };
export declare function launchMuxTerminalDetailed(client: import("./host/client").HostClient, threadId: string, folder: string | null): Promise<MuxTerminalLaunch>;
export declare function confirmMuxTerminalClose(title: string): Promise<boolean>;
export declare function closeMuxTerminal(client: import("./host/client").HostClient, threadId: string, terminalId: string): Promise<boolean>;
export declare function useTerminalRuntime(threadId: string, terminalId: string): TerminalRuntime;
export declare function useTerminalRuntimeRevision(): number;
export declare function useTerminalSurfacesVersion(): number;
export declare function terminalRuntimeOf(threadId: string, terminalId: string): TerminalRuntime;
export declare function setTerminalManualTitle(threadId: string, terminalId: string, title: string | null): void;
export declare function setTerminalMuted(threadId: string, terminalId: string, muted: boolean): void;
export declare function clearTerminalNeedsYou(threadId: string, terminalId: string): void;
export declare function onTerminalNeedsYou(listener: (event: TerminalNeedsYouEvent) => void): () => void;
export declare function terminalOutputTail(threadId: string, terminalId: string): string;
export declare function refreshTerminalWatch(threadId: string, terminalId: string): void;
export declare function terminalSurface(threadId: string, terminalId: string): TerminalSurfaceHandle | null;
export declare function focusedTerminalSurface(): { readonly threadId: string; readonly terminalId: string; readonly handle: TerminalSurfaceHandle } | null;
export declare function terminalLastFocusedAt(threadId: string, terminalId: string): number;
export declare function setAdjacentTerminalResolver(resolver: ((threadId: string) => { readonly threadId: string; readonly terminalId: string } | null) | null): () => void;
export declare function setTerminalToggleOverride(override: (event: KeyboardEvent) => boolean): () => void;
export declare function focusMuxTerminal(threadId: string, terminalId: string): void;

