import { useAtomValue } from "@effect/atom-react";
import { botManageFailure, deriveGoatBotModelSettings } from "@goat2/client-runtime/goatBot";
import { runAtomCommand, squashAtomCommandFailure } from "@goat2/client-runtime/state/runtime";
import type { BotProfile, EnvironmentId, ModelSelection } from "@goat2/contracts";
import { Atom } from "effect/reactivity";
import { useState } from "react";
import { Alert } from "react-native";

import { appAtomRegistry } from "../../state/atom-registry";
import { channelEnvironment } from "../../state/channels";
import { useEnvironmentServerConfig } from "../../state/entities";
import { useEnvironments } from "../../state/environments";
import { goatBotComputerConnectedNow, useGoatBotComputerConnected } from "./goatBotComputerLink";
import { goatBotMemberModelChoice, goatBotMemberModelMenu } from "./goatBotModelMenu";
import type { MobileBotModelRelay } from "./useMobilePoolBotModel";

const NO_PERMISSION = Atom.make(false);

/**
 * Whether a member's model can change here. Older servers drop the key from `channel.updateBot`,
 * so only a server that advertises it is offered the edit, and only while it is connected.
 */
export function useMobileGoatBotMemberModelEditable(environmentId: EnvironmentId | null) {
  const { presentationById } = useEnvironments();
  const connected = useGoatBotComputerConnected(environmentId);
  const supported =
    environmentId !== null &&
    presentationById.get(environmentId)?.serverConfig?.environment.capabilities
      .goatBotMemberModelEdit === true;
  const permitted = useAtomValue(
    supported ? channelEnvironment.updateBot.permissionAtom(environmentId) : NO_PERMISSION,
  );
  return {
    supported,
    permitted,
    editable: supported && permitted && connected,
    offline: supported && permitted && !connected,
  };
}

/** Whether the server stores a member's colour; older ones drop the key, so they get no field. */
export function useMobileGoatBotColorEditable(environmentId: EnvironmentId | null): boolean {
  const { presentationById } = useEnvironments();
  return (
    environmentId !== null &&
    presentationById.get(environmentId)?.serverConfig?.environment.capabilities
      .goatBotProfileColor === true
  );
}

export type MobileGoatBotMemberModelMenu = NonNullable<
  ReturnType<typeof useMobileGoatBotMemberModelMenu>
>;

/** A member chat's header model: what its next turn uses, switchable where the server takes it. */
export function useMobileGoatBotMemberModelMenu(
  member: Pick<BotProfile, "botId" | "environmentId" | "name" | "defaultModelSelection"> | null,
  mainName: string,
  relay?: MobileBotModelRelay,
) {
  const environmentId = member?.environmentId ?? null;
  const localConfig = useEnvironmentServerConfig(environmentId);
  const config = relay?.config ?? localConfig;
  const { environments } = useEnvironments();
  const access = useMobileGoatBotMemberModelEditable(environmentId);
  const { supported, offline } = access;
  const [saving, setSaving] = useState(false);
  if (member === null || !config) return null;
  const computer =
    environments.find((entry) => entry.environmentId === environmentId)?.label ?? "its computer";
  const state = deriveGoatBotModelSettings({
    settings: config.settings,
    providers: config.providers,
    hostProviderEnablement: config.environment?.capabilities?.hostProviderEnablement === true,
  });
  // The ordinary connection check deliberately rejects a secondary. For a relay,
  // the applied route and the owner-qualified roster prove connectivity instead.
  const problem = relay && relay.environmentId !== environmentId ? "Waiting for Hub bots" : relay?.problem;
  const editable = relay ? supported && access.permitted && !problem : access.editable;
  const canChange = editable && !saving;
  const saveSelection = (next: ModelSelection | null) => {
    if (!canChange) return;
    if (relay) {
      if (!next || !relay.canSave(member.botId)) return;
    } else if (!goatBotComputerConnectedNow(member.environmentId)) {
      Alert.alert(`Couldn't change ${member.name}'s model`, `${member.name}'s computer isn't connected.`);
      return;
    }
    setSaving(true);
    void runAtomCommand(appAtomRegistry, channelEnvironment.updateBot, {
      environmentId: member.environmentId,
      input: {
        botId: member.botId, defaultModelSelection: next,
        ...(relay ? { expectedPoolOwner: relay.expectedPoolOwner } : {}),
      },
    }).then((result) => {
      setSaving(false);
      if (result._tag === "Failure")
        Alert.alert(`Couldn't change ${member.name}'s model`, botManageFailure(squashAtomCommandFailure(result)));
    });
  };
  const menu = goatBotMemberModelMenu(state, member, mainName, config.settings.providerInstances);
  return {
    ...menu,
    ...(relay ? { relay, items: menu.items.filter(item => item.id !== "same") } : {}),
    ...(problem ? { label: problem, accessibilityLabel: problem } : {}),
    environmentId: member.environmentId,
    selection: member.defaultModelSelection,
    canChange,
    saving,
    selectSelection: saveSelection,
    // The menu opens even when it cannot change anything, so it says why.
    title: problem ?? (editable
      ? `${member.name}'s model`
      : offline && !relay
        ? `Last read from ${computer}, so ${member.name}'s model may be out of date. Changes need it connected.`
        : supported
          ? `You can't change ${member.name}'s model`
          : `Update GOAT on ${member.name}'s computer to change its model`),
    select: (id: string) => {
      const next = goatBotMemberModelChoice(state, member.defaultModelSelection, id);
      if (next !== undefined) saveSelection(next);
    },
  };
}
