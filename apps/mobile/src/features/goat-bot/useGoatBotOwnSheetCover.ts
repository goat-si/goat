import { useAtomValue } from "@effect/atom-react";
import type { ScopedThreadRef } from "@goat2/contracts";
import { Atom } from "effect/reactivity";
import { useState } from "react";

import { queryDenied } from "../../persistence/queryDenied";
import { environmentThreadDetails } from "../../state/threads";

const NO_HISTORY_ERROR = Atom.make<unknown>(null).pipe(
  Atom.withLabel("goat-bot-history-error:none"),
);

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
  readonly thread: ScopedThreadRef | null;
  readonly isRosterCurrent: (() => boolean) | undefined;
}) {
  const [origin, setOrigin] = useState<SheetOrigin | null>(null);
  const { focused, ownerId, coveringOwner, connectionKey, account, readable, hasShell, shellLive } = input;
  const same = origin !== null && origin.ownerId === ownerId &&
    origin.connectionKey === connectionKey && origin.account === account;
  const covered = !focused && readable && same && ownerId === coveringOwner &&
    (!origin.hadShell || !shellLive || hasShell) && input.isRosterCurrent?.() !== false;
  // A history read can be denied before the session grants change. Release the error
  // subscription together with the items so a late successful read cannot re-arm the sheet.
  const historyError = useAtomValue(
    (focused || covered) && input.thread ? environmentThreadDetails.errorAtom(input.thread) : NO_HISTORY_ERROR,
  );
  const allowed = readable && (historyError == null || !queryDenied(historyError));
  const behindOwnSheet = covered && allowed;
  if ((focused || behindOwnSheet) && allowed && connectionKey !== null) {
    // The first shell can arrive after the sheet opens. Its later absence from a live
    // snapshot means removal, even if the conversation had no shell at focus time.
    if (!same || (hasShell && !origin.hadShell)) {
      setOrigin({ ownerId, connectionKey, account, hadShell: hasShell });
    }
  } else if (origin !== null) {
    setOrigin(null);
  }
  return { behindOwnSheet, historyError };
}
