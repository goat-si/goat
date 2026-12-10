// @v1/surfaces declarations of the multiplexer seam (seam goat2/mux/muxSeam.tsx, Part 7 P1-26 MUX-2).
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
}
export interface MuxTerminalRows {
  readonly rows: ReadonlyArray<MuxTerminalRow>;
  readonly listed: ReadonlySet<string>;
}
export declare function useMuxTerminalRows(threadIds: ReadonlyArray<string>): MuxTerminalRows;
export declare function useMuxTerminalFolder(threadId: string | null, cwd: string | null): string | null;
export declare function launchMuxTerminal(client: import("../../../host/client").HostClient, threadId: string, folder: string): Promise<{ readonly terminalId: string; readonly cwd: string } | null>;
export declare function openTerminalInDrawer(threadId: string, terminalId: string): void;
export declare const MuxTerminalPane: ComponentType<{ readonly threadId: string; readonly terminalId: string; readonly cwd: string; readonly visible: boolean }>;

