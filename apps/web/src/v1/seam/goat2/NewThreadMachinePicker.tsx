import { localizeHostError } from "../../../i18n/hostErrors";
import { useEffect, useState } from "react";
import { ComposerControlChevron } from "../../components/chat/ComposerControl";
import type { MachineRef } from "@goat2/contracts-rs";
import { useFleetFeed } from "../../../fleet/useFleetFeed.ts";
import { findLocalFleetMachine } from "../../../fleet/localMachine.ts";
import { useClient } from "../../../host/HostProvider.tsx";
import { useWebT } from "../../../i18n/index.ts";
import { clearRemoteNewThreadOptions, setRemoteNewThreadOptions, targetNewThreadMachine, useNewThreadDraft } from "./newThreadDraft";

export function NewThreadMachinePicker() {
  const client = useClient();
  const draft = useNewThreadDraft();
  const { snapshot, live } = useFleetFeed();
  const [retry, setRetry] = useState(0);
  const t = useWebT();
  const [error, setError] = useState<string | null>(null);
  const machine = draft.machine;
  // ratchet-allow react-effect-hooks -- synchronize options with the selected remote host and discard stale replies
  useEffect(() => {
    if (!machine) { setError(null); return; }
    let active = true;
    setError(null);
    clearRemoteNewThreadOptions(machine);
    void client.command({ type: "get_machine_new_thread_options", machine }).then((result) => {
      if (!active) return;
      const options = result.value?.machineNewThreadOptions;
      if (!result.ok || !options) { setError((result.error?.message ? localizeHostError(result.error.message) : null) ?? t("newThread.machineOptionsError")); return; }
      setRemoteNewThreadOptions(machine, options.projects, options.providers, options.worktreeProjectIds);
    }).catch((reason: unknown) => { if (active) setError(reason instanceof Error ? reason.message : t("newThread.machineOptionsError")); });
    return () => { active = false; };
  }, [client, machine?.nodeId, retry]);
  const localId = findLocalFleetMachine(snapshot)?.status.machine.nodeId;
  const machines = live ? (snapshot?.machines ?? []).filter((m) => m.status.state === "online" && !m.cached && m.status.machine.nodeId !== localId).map((m) => m.status.machine) : [];
  const selectMachine = (id: string) => targetNewThreadMachine(id ? machines.find((m: MachineRef) => m.nodeId === id) ?? null : null);
  return <div className="flex flex-wrap items-center gap-1 text-xs text-muted-foreground">
    <label className="relative inline-flex h-7 items-center gap-1 rounded-(--control-radius) border border-transparent px-1.75 font-normal text-sm text-foreground/70 hover:bg-accent sm:h-6 sm:text-xs dark:text-muted-foreground">{t("newThread.runOn")} <select aria-label={t("newThread.runOn")} value={machine?.nodeId ?? ""} onChange={(event) => selectMachine(event.target.value)} className="appearance-none bg-transparent pr-3 outline-none focus-visible:ring-2 focus-visible:ring-ring">
      <option value="">{t("newThread.thisMachine")}</option>
      {machine && !machines.some((m) => m.nodeId === machine.nodeId) ? <option value={machine.nodeId} disabled>{machine.name || machine.nodeId}</option> : null}
      {machines.map((m) => <option key={m.nodeId} value={m.nodeId}>{m.name || m.nodeId}</option>)}
    </select><ComposerControlChevron size="xs" className="pointer-events-none absolute right-1" /></label>
    {machine && error ? <span role="alert">{error} <button type="button" onClick={() => setRetry((n) => n + 1)} className="underline">{t("status.action.retry")}</button></span> : null}
    {machine && !error && !draft.remoteProviders ? <span>{t("newThread.machineOptionsLoading")}</span> : null}
  </div>;
}
