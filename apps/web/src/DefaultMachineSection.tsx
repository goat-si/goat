import { defaultExecutionMachineOptions, encodeDefaultExecutionMachine, parseDefaultExecutionMachine } from "@goat2/client";
import { SettingResetButton, SettingsRow, SettingsSection } from "./components/settings/settingsLayout";
import { useExecutionFleet } from "./executionMachine.tsx";
import type { HostGeneralSettingsState } from "./generalSettingsHost.ts";
import { useOptionalHostClient } from "./host/HostProvider.tsx";
import { useSettingsMachineScope } from "./settings/settingsScope.tsx";
import { useWebT } from "./i18n/index.ts";

export function DefaultMachineSection({ host }: { host: HostGeneralSettingsState }) {
  const client = useOptionalHostClient();
  const scope = useSettingsMachineScope();
  const t = useWebT();
  if (!client) return null;
  // General opens on All environments in a fleet. Keep this setting discoverable there without a fan-out.
  if (host.isAllEnvironments) return <SettingsSection id="new-work" title={t("app.executionMachine.section")}>
    <SettingsRow id="default-execution-machine" title={t("app.executionMachine.title")}
      description={t("app.executionMachine.description")}
      control={<select aria-label={t("app.executionMachine.choose")} value="" className="max-w-full truncate rounded-md border border-input bg-transparent px-2 py-1 text-sm"
        onChange={event => scope?.selectMachine(event.currentTarget.value)}>
        <option value="" disabled>{t("app.executionMachine.choose")}</option>
        {scope?.machines.map(machine => <option key={machine.nodeId} value={machine.nodeId}>{machine.name}</option>)}
      </select>} />
  </SettingsSection>;
  return <MachineRow host={host} />;
}

function MachineRow({ host }: { host: HostGeneralSettingsState }) {
  const t = useWebT();
  const fleet = useExecutionFleet();
  const setting = host.settings.defaultExecutionMachine;
  const options = defaultExecutionMachineOptions({ ...fleet, setting });
  const selected = options.find(option => option.value === setting);
  const supported = host.status === "live" && setting !== undefined;
  const disabled = !supported || host.saving.defaultExecutionMachine === true;
  const machine = host.remoteMachine?.name || host.remoteMachine?.nodeId || fleet.localName;
  const hint = host.status !== "live" ? host.unavailableReason
    : !supported ? t("app.executionMachine.update", { machine })
    : selected?.kind === "last" ? t("app.executionMachine.lastHint")
    : !fleet.fleetKnown ? t("app.executionMachine.pending")
    : selected?.kind === "hub" && !selected.nodeId ? t("app.executionMachine.noHub")
    : selected?.missing ? t("app.executionMachine.removedReason", { machine: setting })
    : selected && !selected.available ? t("app.executionMachine.offlineReason", { machine: selected.name ?? selected.value })
    : null;
  const save = (value: string) => {
    const choice = parseDefaultExecutionMachine(value);
    if (choice && !disabled) void host.save("defaultExecutionMachine", { defaultExecutionMachine: encodeDefaultExecutionMachine(choice) });
  };
  return <SettingsSection id="new-work" title={t("app.executionMachine.section")}>
    <SettingsRow id="default-execution-machine" title={t("app.executionMachine.title")}
      description={t("app.executionMachine.description")} status={host.errors.defaultExecutionMachine ?? hint}
      resetAction={supported && setting !== "last" ? <SettingResetButton label={t("app.executionMachine.title")}
        tooltip={t("app.executionMachine.reset")} disabled={disabled} onClick={() => save("last")} /> : null}
      control={<select className="max-w-full truncate rounded-md border border-input bg-transparent px-2 py-1 text-sm"
        aria-label={t("app.executionMachine.title")} value={supported ? setting : ""} disabled={disabled}
        onChange={event => save(event.currentTarget.value)}>
        {!supported && <option value="">—</option>}
        {options.map(option => {
          const label = option.kind === "last" ? t("app.executionMachine.last")
            : option.kind === "hub" ? [t("app.executionMachine.hub"), option.name ?? option.nodeId].filter(Boolean).join(" · ")
            : option.isLocal ? [t("newThread.thisMachine"), option.name].join(" · ") : option.name ?? option.value;
          const suffix = option.available || !fleet.fleetKnown ? "" : " · " + t(option.missing ? "app.executionMachine.removed" : "app.executionMachine.offline");
          return <option key={option.value} value={option.value} disabled={option.missing}>{label}{suffix}</option>;
        })}
      </select>} />
  </SettingsSection>;
}
