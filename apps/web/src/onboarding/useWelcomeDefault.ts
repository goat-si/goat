import { useEffect, useState } from "react";
import { useClient, useHostSelector } from "../host/HostProvider.tsx";
import type { Selection } from "../providers/defaultSelection.ts";
import { readWelcomeSettings, watchWelcomeSettings } from "./welcomeSettings.ts";

/** Read only the host-confirmed default; a refused or pending read never selects a model. */
export function useWelcomeDefault(enabled = true): Selection | null {
  const client = useClient();
  const connection = useHostSelector((snapshot) => snapshot.connection, Object.is);
  const [selection, setSelection] = useState<Selection | null>(null);
  // oxlint-disable-next-line goat/react-effect-budget -- subscribes to confirmed settings writes and rereads the host on reconnect; cleanup prevents stale reads from replacing newer writes.
  useEffect(() => {
    if (!enabled) return;
    let active = true;
    let changed = false;
    const unwatch = watchWelcomeSettings(client, (value) => { changed = true; setSelection(value.defaultModelSelection ?? null); });
    if (connection === "open") void readWelcomeSettings(client).then((result) => {
      if (active && !changed) setSelection(result.ok ? result.value.defaultModelSelection ?? null : null);
    });
    return () => { active = false; unwatch(); };
  }, [client, connection, enabled]);
  return enabled ? selection : null;
}
