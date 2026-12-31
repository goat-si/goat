import { useEffect, useRef, useState } from "react";
import type { HostClient } from "../host/client.ts";
import { localizeHostError } from "../i18n/hostErrors";
import { AgentHistoryRecovery } from "./agentHistory.ts";

export function useAgentHistory(client: HostClient, threadId: string) {
  const [error, setError] = useState<string | null>(null);
  const recoveryRef = useRef<AgentHistoryRecovery | null>(null);
  useEffect(() => {
    setError(null);
    const recovery = new AgentHistoryRecovery(client, threadId, (e) => setError(e.message));
    recoveryRef.current = recovery;
    recovery.start();
    return () => { recoveryRef.current = null; recovery.close(); };
  }, [client, threadId]);
  return {
    error: error ? localizeHostError(error) : error,
    retry: () => { setError(null); recoveryRef.current?.retry(); },
  };
}
