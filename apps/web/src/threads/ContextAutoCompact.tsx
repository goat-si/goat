// The Claude part of the context usage popover: which auto-compact window this chat's Claude account uses. The setting
// belongs to the provider instance on the machine that runs the chat, so it is read and written there.
import { useState } from "react";
import type { MachineRef } from "@goat2/contracts-rs";
import { HostErrorText } from "../i18n/HostErrorText";
import { useWebT } from "../i18n/index.ts";
import {
  AutoCompactPresets,
  autoCompactWindowPayload,
  formatAutoCompactWindow,
  savedAutoCompactWindow,
  AUTO_COMPACT_PRESETS,
} from "../providers/AutoCompactPresets.tsx";
import { useAction, useProviderCall, useProviderEntries, useProvidersRefused } from "../providers/context.tsx";
import { RemoteProvidersScope } from "../providers/RemoteProvidersScope.tsx";
import type { ServerProviderEntry } from "../providers/wire.ts";

interface ContextAutoCompactProps {
  readonly provider: ServerProviderEntry;
  /** The other machine this chat runs on; none for this machine. */
  readonly machine: MachineRef | null | undefined;
  /** A saved change the running Claude process does not use yet. */
  readonly pendingRestart: boolean;
  readonly onSaved: () => void;
}

export function ContextAutoCompact(props: ContextAutoCompactProps) {
  const control = <AutoCompactControl {...props} />;
  return props.machine ? <RemoteProvidersScope machine={props.machine}>{control}</RemoteProvidersScope> : control;
}

function AutoCompactControl({ provider, machine, pendingRestart, onSaved }: ContextAutoCompactProps) {
  const t = useWebT();
  const call = useProviderCall();
  const act = useAction();
  const refused = useProvidersRefused();
  // The write repeats the account's name and on/off state, so it waits for the machine's current list.
  const live = useProviderEntries()?.find((entry) => entry.instanceId === provider.instanceId && entry.driver === provider.driver);
  const [picked, setPicked] = useState<{ readonly tokens: number | null; readonly from: ServerProviderEntry } | null>(null);
  const saved = savedAutoCompactWindow(live ?? provider);
  // Shown at once, until a list newer than the one it was picked from says what is saved (another machine's list can
  // come after its answer). An older host never sends the value, so there the pick stays.
  const value = picked !== null && (picked.from === live || saved === "unknown") ? picked.tokens : saved;
  const custom = value === "unknown"
    ? t("contextUsage.autoCompactCustom")
    : AUTO_COMPACT_PRESETS.includes(value) ? null : formatAutoCompactWindow(value ?? 0);
  const pick = (tokens: number | null) => {
    if (!live) return;
    setPicked({ tokens, from: live });
    void act.run("auto-compact", () => call("goat2.setProviderInstance", autoCompactWindowPayload(live, tokens)))
      .then((ok) => { if (ok) onSaved(); else setPicked(null); });
  };
  const problem = act.error ?? refused;
  const note = machine && !live
    ? t("contextUsage.autoCompactConnecting", { machine: machine.name || machine.nodeId })
    : t(pendingRestart ? "contextUsage.autoCompactSaved" : "contextUsage.autoCompactScope");
  return (
    <div data-context-auto-compact="" className="context-usage-section">
      <div className="context-usage-row">
        <span>{t("contextUsage.autoCompact")}</span>
        {custom ? <span data-context-auto-compact-custom="" className="context-usage-strong">{custom}</span> : null}
      </div>
      <AutoCompactPresets value={value} disabled={!live || act.busy !== null} label={t("contextUsage.autoCompact")} onPick={pick} />
      {problem ? <div role="alert" className="context-usage-error"><HostErrorText message={problem} /></div> : null}
      <div role="status" data-context-auto-compact-note="">{problem ? null : note}</div>
    </div>
  );
}
