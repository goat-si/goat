import { useState } from "react";

interface SheetOrigin {
  readonly ownerId: string;
  readonly connectionKey: string;
  readonly account: string | null;
  readonly hadShell: boolean;
}

/**
 * Only a focused, readable conversation can remain visible under its sheet. Remember its identity,
 * never its messages. Once the cover is broken, a late reply cannot restore it without focus.
 */
export function useGoatBotOwnSheetCover(input: {
  readonly focused: boolean;
  readonly ownerId: string;
  readonly coveringOwner: string | null;
  readonly connectionKey: string | null;
  readonly account: string | null;
  readonly readable: boolean;
  readonly hasShell: boolean;
  readonly shellLive: boolean;
}): boolean {
  const [origin, setOrigin] = useState<SheetOrigin | null>(null);
  const { focused, ownerId, coveringOwner, connectionKey, account, readable, hasShell, shellLive } = input;
  const same = origin !== null && origin.ownerId === ownerId &&
    origin.connectionKey === connectionKey && origin.account === account;
  if (focused && readable && connectionKey !== null) {
    if (!same || origin.hadShell !== hasShell) {
      setOrigin({ ownerId, connectionKey, account, hadShell: hasShell });
    }
    return false;
  }
  if (!focused && readable && same && ownerId === coveringOwner &&
    (!origin.hadShell || !shellLive || hasShell)) return true;
  if (origin !== null) setOrigin(null);
  return false;
}
