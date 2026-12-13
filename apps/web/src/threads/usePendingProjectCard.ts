import { useEffect, useState } from "react";
import type { HostClient } from "../host/client.ts";

// A restored route can refer to any card in history. Do not turn a missing
// row into a new-thread draft until its individual read actually completed.
export function usePendingProjectCard(client: HostClient, key: string | null, caughtUp: boolean) {
  const [answer, setAnswer] = useState<{ key: string; client: HostClient; ok: boolean } | null>(null);
  const target = caughtUp && client.projectPages?.partial ? key : null;
  // ratchet-allow react-effect-hooks -- synchronize an unloaded route with the host after each replay
  useEffect(() => {
    if (target === null) {
      setAnswer(null);
      return;
    }
    let current = true;
    void client.lookupProjectCards([target]).then(ok => {
      if (current) setAnswer({ key: target, client, ok });
    });
    return () => { current = false; };
  }, [client, target]);
  if (target === null) return "idle";
  if (answer?.key !== target || answer.client !== client) return "pending";
  return answer.ok ? "done" : "failed";
}
