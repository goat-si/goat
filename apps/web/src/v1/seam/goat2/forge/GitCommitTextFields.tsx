import { Textarea } from "../../../components/ui/textarea";
import { useEffect, useState } from "react";
import type { HostClient } from "../../../../host/client";

export function useGitTextGeneration(client: HostClient | null): boolean {
  const [enabled, setEnabled] = useState(false);
  // ratchet-allow react-effect-hooks -- follows host readiness and resets it on disconnect
  useEffect(() => {
    setEnabled(false);
    if (!client || typeof client.watchHostStatus !== "function") return;
    return client.watchHostStatus((status) => setEnabled(status?.gitTextGeneration === true));
  }, [client]);
  return enabled;
}

export function GitCommitTextFields({ enabled, message, onMessage, title, onTitle, needsTitle }: {
  readonly enabled: boolean;
  readonly message: string;
  readonly onMessage: (value: string) => void;
  readonly title: string;
  readonly onTitle: (value: string) => void;
  readonly needsTitle: boolean;
}) {
  return <div className="mt-3 space-y-1">
    <p className="text-sm font-medium">{enabled ? "Commit message (optional)" : "Commit message"}</p>
    <Textarea aria-label="Commit message" value={message} onChange={(event) => onMessage(event.target.value)} placeholder={enabled ? "Leave empty to auto-generate" : "Describe your changes"} size="sm" />
    {needsTitle ? <>
      <p className="text-sm font-medium">Pull request title</p>
      <Textarea aria-label="Pull request title" value={title} onChange={(event) => onTitle(event.target.value)} placeholder="Describe your changes" size="sm" />
    </> : null}
  </div>;
}
