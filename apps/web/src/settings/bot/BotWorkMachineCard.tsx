import { useExecutionFleet } from "../../executionMachine.tsx";
import { useClient } from "../../host/HostProvider.tsx";
import { useHostCapability } from "../../host/hostCapabilityHook.ts";
import { useWebT } from "../../i18n/index.ts";
import { BotCard, InlineError, Note, fieldStyle, useCardCommand } from "./ui.tsx";

interface Props {
  botId: string;
  value: string | undefined;
  editable: boolean;
  machineName?: string | null;
}

export function BotWorkMachineCard(props: Props) {
  const supported = useHostCapability(useClient(), "executionMachineDefaults");
  return supported ? <WorkMachine {...props} /> : null;
}

function WorkMachine({ botId, value, editable, machineName }: Props) {
  const t = useWebT();
  const { machines, localName, fleetKnown } = useExecutionFleet();
  const command = useCardCommand(botId + ":default-work-machine");
  const selected = machines.find(machine => machine.nodeId === value);
  const save = async (id: string | null) => {
    const response = await command.run({ type: "update_bot", botId, defaultWorkMachineId: id });
    if (!response?.ok) return;
    const bot = response.value?.bot;
    if (bot?.botId !== botId || (bot.defaultWorkMachineId ?? null) !== id) {
      command.setError(t("app.executionMachine.update", { machine: machineName || localName }));
    }
  };
  const title = t("app.executionMachine.botTitle");
  return <BotCard title={title} description={t("app.executionMachine.botDescription")} busy={command.busy} data="work-machine">
    <select aria-label={title} value={value ?? ""} disabled={!editable || command.busy} style={fieldStyle(!editable)}
      onChange={event => void save(event.currentTarget.value || null)}>
      <option value="">{t("app.executionMachine.notSet")}</option>
      {machines.map(machine => <option key={machine.nodeId} value={machine.nodeId}>
        {machine.name}{machine.available ? "" : " · " + t("app.executionMachine.offline")}
      </option>)}
      {value && !selected && <option value={value} disabled>{value}{fleetKnown ? " · " + t("app.executionMachine.removed") : ""}</option>}
    </select>
    {!value ? <Note>{t("app.executionMachine.notSetHint")}</Note>
      : selected && !selected.available ? <Note>{t("app.executionMachine.offlineReason", { machine: selected.name })}</Note> : null}
    {command.error && <InlineError>{command.error}</InlineError>}
  </BotCard>;
}
