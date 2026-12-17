import { localBotCommandsAllowed, poolOwnerSnapshot, subscribePoolOwners } from "./mobilePoolOwner";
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
import * as Cause from "effect/Cause";
import { useRef, useState, useSyncExternalStore } from "react";
import { Alert } from "react-native";

import { channelEnvironment } from "../../state/channels";
import { useEnvironmentServerConfig } from "../../state/entities";
import { useHubBotModel } from "../../state/hubBotModel";
import { serverEnvironment } from "../../state/server";
import { readEnvironmentScope } from "../../state/session";
import { useAtomCommand } from "../../state/use-atom-command";
import { goatBotModelMenu, goatBotModelMenuPatch } from "./goatBotModelMenu";
import { pickMobileGoatBotHomeEnvironment } from "./goatBotHomeMode";
import { useMobileGoatBotMember } from "./useMobileBotRoster";
import { useMobileGoatBotHomeSettings } from "./useMobileGoatBotHomeSettings";

const NO_PERMISSION = Atom.make(false);

type MainBotModelRef = Pick<BotProfile, "botId" | "defaultModelSelection">;

/** The host's own words for a refused change (an older Hub, the Hub offline), when it gave them. */
function refusalProblem(result: unknown): string | null {
  const cause = (result as { readonly cause?: unknown } | null)?.cause;
  if (!Cause.isCause(cause)) return null;
  const problem = (Cause.squash(cause) as { readonly deliverableProblem?: unknown } | null)?.deliverableProblem;
  return typeof problem === "string" && problem.trim().length > 0 ? problem : null;
}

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
) {
  const config = useEnvironmentServerConfig(environmentId);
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
  const problem = useRef<string | null>(null);
  // Through a secondary the bot answers on the Hub: its models are the Hub's, and the change goes there.
  const readings = useSyncExternalStore(subscribePoolOwners, poolOwnerSnapshot, poolOwnerSnapshot);
  const viaHub = environmentId !== null && !localBotCommandsAllowed(environmentId);
  const hub = useHubBotModel(environmentId, viaHub ? readings.get(environmentId)?.value?.owner : null);
  if (environmentId === null || !config || (viaHub && (hub === null || !mainBot))) return null;
  // On the Hub its own provider entries say what is enabled: this host's instance settings describe this host.
  const effectiveSettings =
    hub !== null && mainBot
      ? { ...config.settings, providerInstances: {}, goatBotModelSelection: mainBot.defaultModelSelection }
      : supportsBotModelUpdate && mainBot !== undefined && mainBot !== null
        ? { ...config.settings, goatBotModelSelection: mainBot.defaultModelSelection }
        : config.settings;
  const state = deriveGoatBotModelSettings({
    settings: effectiveSettings,
    providers: hub?.providers ?? config.providers,
    hostProviderEnablement: hub !== null || config.environment?.capabilities?.hostProviderEnablement === true,
  });
  const modelAllowed = (hub !== null || (supportsBotModelUpdate ? mayUpdateBot : canWrite)) && !saving;
  function save(patch: ServerSettingsPatch): Promise<boolean> {
    if (environmentId === null || saving || (viaHub && hub === null)) return Promise.resolve(false);
    if (viaHub && !isGoatBotModelOnlyPatch(patch)) return Promise.resolve(false);
    if (isGoatBotModelOnlyPatch(patch) && (supportsBotModelUpdate || hub !== null)) {
      if (hub === null && !mayUpdateBot) return Promise.resolve(false);
      if (patch.goatBotModelSelection == null) {
        setError("Clearing GOAT Bot's model back to Automatic is not supported on this host.");
        return Promise.resolve(false);
      }
      setSaving(true);
      setError(null);
      problem.current = null;
      return updateBot({
        environmentId,
        input: {
          botId: mainBot?.botId ?? BotId.make(MAIN_BOT_ID),
          defaultModelSelection: patch.goatBotModelSelection,
          ...(hub !== null ? { expectedPoolOwner: hub.route.expectedPoolOwner } : {}),
        },
      })
        .then((result) => {
          if (result._tag !== "Success") problem.current = refusalProblem(result);
          return result._tag === "Success";
        })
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
    supportsBotModelUpdate: supportsBotModelUpdate || hub !== null,
    /** Through a secondary the change goes to the Hub with its own model list (no settings sheet of this host). */
    viaHub: hub !== null,
    /** Why the last change was refused, in the host's words, when it said. */
    lastProblem: () => problem.current,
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
  const { main } = useMobileGoatBotMember(undefined);
  const diagnosedHome = goatBotDiagnosticsHome(
    home,
    pickMobileGoatBotHomeEnvironment(home.environments, home.botRef, home.pickedEnvironmentId),
    home.environments,
  );
  const environmentId =
    (diagnosedHome.state === "claimed" || diagnosedHome.state === "fixed") &&
    diagnosedHome.homeConnected
      ? goatBotDiagnosticsHomeId(diagnosedHome)
      : null;
  const model = useMobileGoatBotModel(
    environmentId,
    environmentId !== null && writableIds.has(environmentId),
    main,
  );
  if (model === null) return null;
  const rawMenu = goatBotModelMenu(
    model.state,
    goatBotName(main),
    model.settings.providerInstances,
  );
  const failed = () =>
    Alert.alert(`Couldn't change ${goatBotName(main)}'s model`, model.lastProblem() ?? "Try again in a moment.");
  return {
    ...rawMenu,
    environmentId,
    selection: model.state.selection,
    // `update_bot` cannot clear defaultModelSelection back to null, so omit Automatic on that path.
    items: model.supportsBotModelUpdate
      ? rawMenu.items.filter((item) => item.id !== "automatic")
      : rawMenu.items,
    disabled: !model.modelAllowed,
    saving: model.saving,
    // The settings sheet builds its choices from this host's providers; through a secondary the pill's own list
    // (the Hub's models) is the only picker.
    ...(model.viaHub
      ? {}
      : {
          selectSelection: (selection: ModelSelection) => {
            if (!model.modelAllowed) return;
            void model.save({ goatBotModelSelection: selection }).then((saved) => {
              if (!saved) failed();
            });
          },
        }),
    select: (id: string) => {
      const patch = goatBotModelMenuPatch(model.state, id);
      if (patch === null || !model.modelAllowed) return;
      void model.save(patch).then((saved) => {
        if (!saved) failed();
      });
    },
  };
}
