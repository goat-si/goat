export function nextActiveSplitTerminalId(
  previousTerminalIds: ReadonlyArray<string>,
  remainingTerminalIds: ReadonlyArray<string>,
  closedTerminalId: string,
): string {
  const index = Math.min(
    previousTerminalIds.indexOf(closedTerminalId),
    remainingTerminalIds.length - 1,
  );
  return remainingTerminalIds[index] ?? remainingTerminalIds[0] ?? "";
}

export function withClosedSplitTerminal<
  T extends {
    readonly id: string;
    readonly kind: string;
    readonly terminalIds?: ReadonlyArray<string>;
    readonly activeTerminalId?: string;
  },
>(
  surfaces: ReadonlyArray<T>,
  surfaceId: string,
  terminalIds: ReadonlyArray<string>,
  closedTerminalId: string,
): T[] {
  return surfaces.map((entry) =>
    entry.id === surfaceId && entry.kind === "terminal"
      ? {
          ...entry,
          terminalIds,
          activeTerminalId:
            entry.activeTerminalId === closedTerminalId
              ? nextActiveSplitTerminalId(entry.terminalIds ?? [], terminalIds, closedTerminalId)
              : entry.activeTerminalId,
        }
      : entry,
  );
}
