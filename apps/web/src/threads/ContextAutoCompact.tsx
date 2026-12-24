// The Claude part of the context usage popover: which auto-compact window this chat's Claude account uses. The setting
// belongs to the provider instance on the machine that runs the chat, so it is read and written there.
import type { ReactNode } from "react";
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
import { useProviderCall, useProviderEntries, useProvidersRefused } from "../providers/context.tsx";
import { RemoteProvidersScope } from "../providers/RemoteProvidersScope.tsx";
import type { ServerProviderEntry } from "../providers/wire.ts";

/** One chat's change of the window. The ring holds it, so closing the popover loses neither the answer nor a refusal. */
export interface AutoCompactChange {
  readonly busy: boolean;
  readonly error: string | null;
  /** A change was saved while this chat was on screen. */
  readonly saved: boolean;
  /** What was picked, and the entry it was picked from: shown until a newer entry says what is saved. */
  readonly picked: { readonly tokens: number | null; readonly from: ServerProviderEntry } | null;
}
export const NO_AUTO_COMPACT_CHANGE: AutoCompactChange = { busy: false, error: null, saved: false, picked: null };

/** The provider list of the machine that runs the chat, live while it is mounted. */
export function ContextProviderScope({ machine, children }: { readonly machine: MachineRef | null | undefined; readonly children: ReactNode }) {
  return machine ? <RemoteProvidersScope machine={machine}>{children}</RemoteProvidersScope> : children;
}

export function ContextAutoCompact({ provider, machine, hasRun, change, onChange }: {
  readonly provider: ServerProviderEntry;
  /** The other machine this chat runs on; none for this machine. */
  readonly machine: MachineRef | null | undefined;
  /** Claude has reported usage here, so a process may still run with the window it started with. */
  readonly hasRun: boolean;
  readonly change: AutoCompactChange;
  readonly onChange: (next: AutoCompactChange) => void;
}) {
  const t = useWebT();
  const call = useProviderCall();
  const refused = useProvidersRefused();
  const entries = useProviderEntries();
  // The write repeats the account's name and on/off state, so it waits for the machine's current list.
  const live = entries?.find((entry) => entry.instanceId === provider.instanceId && entry.driver === provider.driver);
  // Another machine's list can come after its answer, so the pick stays until then.
  const value = change.picked !== null && change.picked.from === live ? change.picked.tokens : savedAutoCompactWindow(live ?? provider);
  const custom = value === "unknown"
    ? t("contextUsage.autoCompactConfigured")
    : AUTO_COMPACT_PRESETS.includes(value) ? null : formatAutoCompactWindow(value ?? 0);
  const pick = (tokens: number | null) => {
    if (!live) return;
    onChange({ busy: true, error: null, saved: change.saved, picked: { tokens, from: live } });
    call("goat2.setProviderInstance", autoCompactWindowPayload(live, tokens)).then(
      () => onChange({ busy: false, error: null, saved: true, picked: { tokens, from: live } }),
      (error: unknown) => onChange({ busy: false, error: error instanceof Error ? error.message : String(error), saved: change.saved, picked: null }),
    );
  };
  const problem = change.error ?? refused;
  const note = live
    ? t(change.saved && hasRun ? "contextUsage.autoCompactSaved" : "contextUsage.autoCompactScope")
    : entries !== null
      ? t("contextUsage.autoCompactGone")
      : machine ? t("contextUsage.autoCompactConnecting", { machine: machine.name || machine.nodeId }) : null;
  return (
    <div data-context-auto-compact="" className="context-usage-section">
      <div className="context-usage-row">
        <span>{t("contextUsage.autoCompact")}</span>
        {custom ? <span data-context-auto-compact-custom="" className="context-usage-strong">{custom}</span> : null}
      </div>
      <AutoCompactPresets value={value} disabled={!live || change.busy} label={t("contextUsage.autoCompact")} onPick={pick} />
      {problem ? <div role="alert" className="context-usage-error"><HostErrorText message={problem} /></div> : null}
      <div role="status" data-context-auto-compact-note="">{problem ? null : note}</div>
    </div>
  );
}
