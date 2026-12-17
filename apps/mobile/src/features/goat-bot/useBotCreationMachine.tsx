import type { EnvironmentId } from "@goat2/contracts";
import { useState } from "react";
import { View } from "react-native";
import { parseRemoteMachineKey } from "../../lib/fleetMachineKey";
import { AppText as Text } from "../../components/ui/AppText";
import { useSafeGT } from "../../i18n/safeGT";
import {
  MachineAction,
  MachineNotice,
  machineBlockMessage,
} from "../../components/ui/MachinePicker";
import { botCreationTarget } from "../../state/execution-machine/mobileExecutionMachine";
import { useExecutionMachine } from "../../state/execution-machine/useExecutionMachine";
import { useMobileBotManage } from "./useMobileBotManage";

export function useBotCreationMachine(locked?: EnvironmentId | null) {
  const gt = useSafeGT();
  const host = useExecutionMachine();
  const [picked, setPicked] = useState<EnvironmentId | null>(null);
  const [choosing, setChoosing] = useState(false);
  const environmentId = locked ?? picked ?? botCreationTarget(host);
  const manage = useMobileBotManage(environmentId, undefined, host.primary);
  const name = host.machines.find((m) => m.environmentId === environmentId)?.name;
  const blocked = machineBlockMessage(gt, host.resolution);
  const message =
    environmentId !== null
      ? null
      : (blocked ??
        gt("Bots on {machine} are created from a computer, or pair this phone with it.", {
          machine: host.resolution.kind === "remote" ? host.resolution.name : host.localName,
        }));
  const direct = host.machines.filter(
    (m) => m.available && !parseRemoteMachineKey(m.environmentId),
  );
  const row =
    message !== null ? (
      <MachineNotice
        catalog={host}
        pairedOnly
        onPick={setPicked}
        message={message}
        retry={host.failed ? host.retry : undefined}
      />
    ) : (
      <View>
        <View className="min-h-12 flex-row items-center justify-between gap-3">
          <Text className="text-sm text-foreground-muted">{gt("Runs on")}</Text>
          <MachineAction
            title={name ?? environmentId ?? ""}
            disabled={!!locked || direct.length < 2}
            onPress={() => setChoosing(!choosing)}
          />
        </View>
        {choosing
          ? direct.map((m) => (
              <MachineAction
                key={m.nodeId}
                title={m.name}
                onPress={() => {
                  setPicked(m.environmentId);
                  setChoosing(false);
                }}
              />
            ))
          : null}
      </View>
    );
  return { environmentId, manage, row };
}
