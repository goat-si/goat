import { useWebT } from "../../../../i18n/index";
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
  const t = useWebT();
  return <div className="mt-3 space-y-1">
    <p className="text-sm font-medium">{enabled ? t("forge.commitMessageOptional") : t("forge.commitMessage")}</p>
    <Textarea aria-label={t("forge.commitMessage")} value={message} onChange={(event) => onMessage(event.target.value)} placeholder={enabled ? t("forge.autoGenerate") : t("forge.describeChanges")} size="sm" />
    {needsTitle ? <>
      <p className="text-sm font-medium">{t("forge.pullRequestTitle")}</p>
      <Textarea aria-label={t("forge.pullRequestTitle")} value={title} onChange={(event) => onTitle(event.target.value)} placeholder={t("forge.describeChanges")} size="sm" />
    </> : null}
  </div>;
}
