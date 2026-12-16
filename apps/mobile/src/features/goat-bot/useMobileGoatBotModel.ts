import { useMobilePoolBotModel, type MobileBotModelRelay } from "./useMobilePoolBotModel";
import { localBotCommandsAllowed } from "./mobilePoolOwner";
import { useAtomValue } from "@effect/atom-react";
import {
  deriveGoatBotModelSettings,
  goatBotDiagnosticsHome,
  goatBotDiagnosticsHomeId,
  goatBotName,
} from "@goat2/client-runtime/goatBot";
import {
  AuthSettingsWriteScope,
  BotId,
  MAIN_BOT_ID,
  type BotProfile,
  type EnvironmentId,
  type ModelSelection,
  type ServerSettingsPatch,
} from "@goat2/contracts";
import { Atom } from "effect/reactivity";
import { useState } from "react";
import { Alert } from "react-native";

import { channelEnvironment } from "../../state/channels";
import { useEnvironmentServerConfig } from "../../state/entities";
import { serverEnvironment } from "../../state/server";
import { readEnvironmentScope } from "../../state/session";
import { useAtomCommand } from "../../state/use-atom-command";
import { goatBotModelMenu, goatBotModelMenuPatch } from "./goatBotModelMenu";
import { pickMobileGoatBotHomeEnvironment } from "./goatBotHomeMode";
import { useMobileGoatBotMember } from "./useMobileBotRoster";
import { useMobileGoatBotHomeSettings } from "./useMobileGoatBotHomeSettings";

const NO_PERMISSION = Atom.make(false);

type MainBotModelRef = Pick<BotProfile, "botId" | "defaultModelSelection">;

function isGoatBotModelOnlyPatch(
  patch: ServerSettingsPatch,
): patch is { readonly goatBotModelSelection: ServerSettingsPatch["goatBotModelSelection"] } {
  const keys = Object.keys(patch);
  return keys.length === 1 && keys[0] === "goatBotModelSelection";
}

/** GOAT Bot's model on its home computer. Settings and the GOAT Bot header save it the same way. */
export function useMobileGoatBotModel(
  environmentId: EnvironmentId | null,
  canWrite: boolean,
  mainBot?: MainBotModelRef | null,
  relay?: MobileBotModelRelay,
) {
  const localConfig = useEnvironmentServerConfig(environmentId);
  const config = relay?.config ?? localConfig;
  const supportsBotModelUpdate =
    config?.environment.capabilities.goatBotMemberModelEdit === true;
  const mayUpdateBot = useAtomValue(
    environmentId !== null && supportsBotModelUpdate
      ? channelEnvironment.updateBot.permissionAtom(environmentId)
      : NO_PERMISSION,
  );
  const updateBot = useAtomCommand(channelEnvironment.updateBot, {
    label: "GOAT Bot model update",
    reportFailure: false,
  });
  const updateSettings = useAtomCommand(serverEnvironment.updateSettings, {
    label: "environment settings update",
    reportFailure: false,
  });
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  if (environmentId === null || !config || (!relay && !localBotCommandsAllowed(environmentId))) return null;
  const effectiveSettings =
    supportsBotModelUpdate && mainBot !== undefined && mainBot !== null
      ? { ...config.settings, goatBotModelSelection: mainBot.defaultModelSelection }
      : config.settings;
  const state = deriveGoatBotModelSettings({
    settings: effectiveSettings,
    providers: config.providers,
    hostProviderEnablement: config.environment?.capabilities?.hostProviderEnablement === true,
  });
  const modelAllowed = !saving && (relay
    ? !relay.problem && supportsBotModelUpdate && mayUpdateBot
    : supportsBotModelUpdate ? mayUpdateBot : canWrite);
  function save(patch: ServerSettingsPatch): Promise<boolean> {
    if (environmentId === null || saving) return Promise.resolve(false);
    if (relay) {
      if (!modelAllowed || !mainBot || !isGoatBotModelOnlyPatch(patch) || !relay.canSave(mainBot.botId))
        return Promise.resolve(false);
    } else if (!localBotCommandsAllowed(environmentId)) return Promise.resolve(false);
    if (isGoatBotModelOnlyPatch(patch) && supportsBotModelUpdate) {
      if (!mayUpdateBot) return Promise.resolve(false);
      if (patch.goatBotModelSelection == null) {
        setError("Clearing GOAT Bot's model back to Automatic is not supported on this host.");
        return Promise.resolve(false);
      }
      setSaving(true);
      setError(null);
      return updateBot({
        environmentId,
        input: {
          botId: mainBot?.botId ?? BotId.make(MAIN_BOT_ID),
          defaultModelSelection: patch.goatBotModelSelection,
          ...(relay ? { expectedPoolOwner: relay.expectedPoolOwner } : {}),
        },
      })
        .then((result) => result._tag === "Success")
        .catch(() => false)
        .then((saved) => {
          setError(saved ? null : "Could not update GOAT Bot settings.");
          return saved;
        })
        .finally(() => setSaving(false));
    }
    if (!readEnvironmentScope(environmentId, AuthSettingsWriteScope)) return Promise.resolve(false);
    setSaving(true);
    setError(null);
    return updateSettings({ environmentId, input: { patch } })
      .then((result) => result._tag === "Success")
      .catch(() => false)
      .then((saved) => {
        setError(saved ? null : "Could not update GOAT Bot settings.");
        return saved;
      })
      .finally(() => setSaving(false));
  }
  return {
    state,
    settings: effectiveSettings,
    saving,
    error,
    allowed: canWrite && !saving,
    modelAllowed,
    supportsBotModelUpdate,
    save,
  };
}

/**
 * The GOAT Bot composer's model menu, or null until GOAT Bot's home computer is connected. The
 * home is the claimed one, or on a machine that takes no Home claims (a GOAT 2 host) the machine
 * the bot runs on, as the status card reads it.
 */
export function useMobileGoatBotModelMenu() {
  const home = useMobileGoatBotHomeSettings();
  const { writableIds } = home;
  const roster = useMobileGoatBotMember(undefined);
  const { main } = roster;
  const relay = useMobilePoolBotModel(roster);
  const diagnosedHome = goatBotDiagnosticsHome(
    home,
    pickMobileGoatBotHomeEnvironment(home.environments, home.botRef, home.pickedEnvironmentId),
    home.environments,
  );
  const environmentId = relay?.environmentId ?? (
    (diagnosedHome.state === "claimed" || diagnosedHome.state === "fixed") &&
    diagnosedHome.homeConnected
      ? goatBotDiagnosticsHomeId(diagnosedHome)
      : null);
  const model = useMobileGoatBotModel(
    environmentId,
    environmentId !== null && writableIds.has(environmentId),
    main,
    relay,
  );
  if (model === null) return null;
  const rawMenu = goatBotModelMenu(
    model.state,
    goatBotName(main),
    model.settings.providerInstances,
  );
  return {
    ...rawMenu,
    ...(relay ? { relay } : {}),
    ...(relay?.problem ? { label: relay.problem, accessibilityLabel: relay.problem } : {}),
    environmentId,
    selection: model.state.selection,
    // `update_bot` cannot clear defaultModelSelection back to null, so omit Automatic on that path.
    items: model.supportsBotModelUpdate
      ? rawMenu.items.filter((item) => item.id !== "automatic")
      : rawMenu.items,
    disabled: !model.modelAllowed,
    saving: model.saving,
    selectSelection: (selection: ModelSelection) => {
      if (!model.modelAllowed) return;
      void model.save({ goatBotModelSelection: selection }).then((saved) => {
        if (!saved)
          Alert.alert(`Couldn't change ${goatBotName(main)}'s model`, "Try again in a moment.");
      });
    },
    select: (id: string) => {
      const patch = goatBotModelMenuPatch(model.state, id);
      if (patch === null || !model.modelAllowed) return;
      void model.save(patch).then((saved) => {
        if (!saved)
          Alert.alert(`Couldn't change ${goatBotName(main)}'s model`, "Try again in a moment.");
      });
    },
  };
}
