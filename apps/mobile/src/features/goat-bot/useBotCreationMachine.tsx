import type { EnvironmentId } from "@goat2/contracts";
import { useState, useSyncExternalStore } from "react";
import { View } from "react-native";
import { parseRemoteMachineKey } from "../../lib/fleetMachineKey";
import { AppText as Text } from "../../components/ui/AppText";
import { useSafeGT } from "../../i18n/safeGT";
import {
  MachineAction,
  MachineNotice,
  machineBlockMessage,
} from "../../components/ui/MachinePicker";
import {
  botCreationTarget,
  resolvePoolBotCreationTarget,
} from "../../state/execution-machine/mobileExecutionMachine";
import { useExecutionMachine } from "../../state/execution-machine/useExecutionMachine";
import {
  localBotCommandsAllowed,
  poolOwnerSnapshot,
  subscribePoolOwners,
} from "./mobilePoolOwner";
import { useMobileBotManage } from "./useMobileBotManage";

export function useBotCreationMachine(locked?: EnvironmentId | null) {
  const gt = useSafeGT();
  const host = useExecutionMachine();
  const poolReadings = useSyncExternalStore(
    subscribePoolOwners,
    poolOwnerSnapshot,
    poolOwnerSnapshot,
  );
  const [picked, setPicked] = useState<EnvironmentId | null>(null);
  const [choosing, setChoosing] = useState(false);
  const poolTarget = resolvePoolBotCreationTarget(host, poolReadings);
  const direct = host.machines.filter(
    (m) =>
      m.available &&
      !parseRemoteMachineKey(m.environmentId) &&
      localBotCommandsAllowed(m.environmentId),
  );
  const validPicked =
    picked !== null && localBotCommandsAllowed(picked) ? picked : null;
  const defaultTarget =
    poolTarget.kind === "standalone"
      ? botCreationTarget(host)
      : poolTarget.kind === "direct"
        ? poolTarget.environmentId
        : null;
  const environmentId = locked ?? validPicked ?? defaultTarget;
  const manage = useMobileBotManage(environmentId, undefined, host.primary);
  const name = host.machines.find((m) => m.environmentId === environmentId)?.name;
  const blocked = machineBlockMessage(gt, host.resolution);
  const message =
    environmentId !== null
      ? null
      : poolTarget.kind === "waiting"
        ? gt("Checking your default machine...")
        : poolTarget.kind === "offline"
          ? gt("{machine} is offline.", { machine: poolTarget.name })
          : poolTarget.kind === "unpaired"
            ? gt("Bots on {machine} are created from a computer, or pair this phone with it.", {
                machine: poolTarget.name,
              })
            : (blocked ??
              gt("Bots on {machine} are created from a computer, or pair this phone with it.", {
                machine: host.resolution.kind === "remote" ? host.resolution.name : host.localName,
              }));
  const row =
    message !== null ? (
      poolTarget.kind === "standalone" ? (
        <MachineNotice
          catalog={host}
          pairedOnly
          onPick={setPicked}
          message={message}
          retry={host.failed ? host.retry : undefined}
        />
      ) : (
        <View className="gap-1 py-2">
          <Text accessibilityRole="alert" className="text-sm text-foreground">
            {message}
          </Text>
          {direct.length > 0 ? (
            <View className="flex-row flex-wrap gap-x-4">
              <MachineAction
                title={gt("Choose machine")}
                onPress={() => setChoosing(!choosing)}
              />
            </View>
          ) : null}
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
      )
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
