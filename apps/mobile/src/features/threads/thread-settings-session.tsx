import {
  getPromptControlledTraits,
  getTraitSelectChange,
  replaceDescriptorCurrentValue,
} from "@goat2/client-runtime/model-traits";
import { DEFAULT_SERVER_SETTINGS, ProviderInstanceId } from "@goat2/contracts";
import type {
  EnvironmentId,
  ModelSelection,
  ProjectId,
  ProviderOptionDescriptor,
  ProviderOptionSelection,
  RuntimeMode,
  ProviderInteractionMode,
  ServerSettings,
} from "@goat2/contracts";
import {
  modelPreferencesMigrationPatch,
  resolveModelPreferences,
} from "@goat2/shared/serverSettings";
import { buildProviderOptionSelectionsFromDescriptors } from "@goat2/shared/model";
import { RegistryContext, useAtomMount, useAtomValue } from "@effect/atom-react";
import * as Haptics from "expo-haptics";
import { AsyncResult } from "effect/reactivity";
import { createContext, use, useEffect, useRef, useState, type ReactNode } from "react";

import { isAtomCommandInterrupted } from "@goat2/client-runtime/state/runtime";
import * as Dialog from "../../components/ui/Dialog";
import { environmentCatalog } from "../../connection/catalog";
import {
  buildModelOptions,
  groupByProvider,
  serverConfigForCwd,
  type ModelOption,
  type ProviderGroup,
} from "../../lib/modelOptions";
import { mobilePreferencesAtom } from "../../state/preferences";
import { providerWorkspaceSnapshotRefresh } from "../../state/provider-workspace-snapshot-refresh";
import { useEnvironmentQuery } from "../../state/query";
import { environmentServerConfigsAtom, serverEnvironment } from "../../state/server";
import { useAtomCommand } from "../../state/use-atom-command";
import {
  compatibleRuntimeModeForChoices,
  runtimeModeChoicesForSupportedModes,
} from "./thread-settings-options";
import type { PersistenceToggle } from "./threadPersistence";
import { commandFailureText } from "../../lib/commandFailureText";
import { canSelectModel, modelFavoriteKey } from "./thread-settings-sheet-state";

const EMPTY_MODEL_FAVORITES: ReadonlyArray<{
  readonly provider: ProviderInstanceId;
  readonly model: string;
}> = [];
// Servers that predate `migrateModelPreferences` drop it and keep reporting null favorites.
const attemptedMigrationGenerations = new Map<EnvironmentId, number>();

export type ThreadSettingsSessionProps = {
  readonly persistencePending?: boolean | undefined;
  readonly persistence?: PersistenceToggle | undefined;
  readonly environmentId: EnvironmentId | null;
  readonly projectId: ProjectId | null;
  readonly cwd: string | null;
  readonly providerInstanceId?: ProviderInstanceId;
  readonly lockedProviderInstanceId?: ProviderInstanceId;
  readonly providerGroups: ReadonlyArray<ProviderGroup>;
  readonly selectedModel: ModelSelection | null;
  readonly prompt: string;
  readonly onPromptChange: (prompt: string) => void;
  readonly reportedModelSelection?: ModelSelection | null;
  readonly onSelectModel: (option: ModelOption) => void;
  readonly inheritedModelChoice?: { readonly label: string; readonly selected: boolean; readonly select: () => void } | undefined;
  readonly restoreSelection?: (selection: ModelSelection) => ModelSelection;
  readonly optionDescriptors: ReadonlyArray<ProviderOptionDescriptor>;
  readonly onUpdateOptionSelections: (selections: ReadonlyArray<ProviderOptionSelection>) => void;
  readonly runtimeMode: RuntimeMode | null;
  readonly onUpdateRuntimeMode?: ((mode: RuntimeMode) => void) | undefined;
  readonly interactionMode?: ProviderInteractionMode;
  readonly onUpdateInteractionMode?: ((mode: ProviderInteractionMode) => void) | undefined;
};

export type ThreadSettingsSessionValue = {
  readonly persistence?: PersistenceToggle | undefined;
  readonly environmentId: EnvironmentId | null;
  readonly providerInstanceId?: ProviderInstanceId;
  readonly providerGroups: ReadonlyArray<ProviderGroup>;
  /** The thread's model, even when the catalog hides it; null only when no provider lists it. */
  readonly appliedModel: ModelOption | null;
  readonly appliedModelSelection: ModelSelection | null;
  readonly favoriteKeys: ReadonlySet<string>;
  readonly favoritesLoaded: boolean;
  readonly toggleFavorite: (option: ModelOption) => void;
  readonly toggleHidden: (option: ModelOption) => void;
  readonly pendingHiddenKeys: ReadonlySet<string>;
  readonly manageHidden: boolean;
  readonly setManageHidden: (value: boolean) => void;
  readonly runtimeMode: RuntimeMode | null;
  readonly runtimeModeChoices: ReturnType<typeof runtimeModeChoicesForSupportedModes>;
  readonly onUpdateRuntimeMode?: ((mode: RuntimeMode) => void) | undefined;
  readonly interactionMode?: ProviderInteractionMode;
  readonly onUpdateInteractionMode?: ((mode: ProviderInteractionMode) => void) | undefined;
  readonly descriptors: ReadonlyArray<ProviderOptionDescriptor>;
  readonly promptTraits: ReturnType<typeof getPromptControlledTraits>;
  readonly reportedModelSelection: ModelSelection | null;
  readonly providerExpansionOverrides: ReadonlySet<string>;
  readonly hasLegacyModels: boolean;
  readonly favoritesOnly: boolean;
  readonly providerFilter: string | null;
  readonly searchQuery: string;
  readonly showLegacy: boolean;
  readonly applyOptionChange: (id: string, value: string | boolean) => void;
  /**
   * Applies several option changes as one selection update (a slider step that also turns Ultracode
   * off); `leavePersistence` also turns Persistent off in the same update.
   */
  readonly applyOptionChanges: (
    changes: ReadonlyArray<{ readonly id: string; readonly value: string | boolean }>,
    options?: { readonly leavePersistence?: boolean },
  ) => void;
  readonly isApplied: (option: ModelOption) => boolean;
  /** Applies the model now; false when it cannot be used. */
  readonly selectModel: (option: ModelOption) => boolean;
  readonly inheritedModelChoice?: ThreadSettingsSessionProps["inheritedModelChoice"];
  readonly setFavoritesOnly: (favoritesOnly: boolean) => void;
  readonly setProviderFilter: (providerKey: string | null) => void;
  readonly setSearchQuery: (query: string) => void;
  readonly setShowLegacy: (showLegacy: boolean) => void;
  readonly toggleProvider: (providerKey: string) => void;
  /** The provider whose catalog for this folder the picker keeps fresh. */
  readonly workspaceScan: { readonly instanceId: ProviderInstanceId; readonly cwd: string } | null;
};

const ThreadSettingsSessionContext = createContext<ThreadSettingsSessionValue | null>(null);

export function ThreadSettingsSessionProvider(
  props: ThreadSettingsSessionProps & { readonly children: ReactNode },
) {
  const registry = use(RegistryContext);
  const preferences = useAtomValue(mobilePreferencesAtom);
  const configs = useAtomValue(environmentServerConfigsAtom);
  const config = props.environmentId ? configs.get(props.environmentId) : undefined;
  const settings = config?.settings;
  const connection = useEnvironmentQuery(
    props.environmentId ? environmentCatalog.stateAtom(props.environmentId) : null,
  ).data;
  const connectionGeneration = connection?.phase === "connected" ? connection.generation : null;
  const [manageHidden, setManageHidden] = useState(false);
  const pendingHidden = useRef(new Set<string>());
  const pendingFavorites = useRef(
    new Map<string, { favorite: boolean; settings: ServerSettings; pending: boolean }>(),
  );
  const [pendingHiddenKeys, setPendingHiddenKeys] = useState<ReadonlySet<string>>(() => new Set());
  const providerGroups =
    manageHidden && config
      ? groupByProvider(
          buildModelOptions(
            serverConfigForCwd(config, props.cwd),
            props.selectedModel,
            props.lockedProviderInstanceId,
            props.projectId,
            true,
          ),
        )
      : props.providerGroups;
  const legacyFavorites = AsyncResult.isSuccess(preferences)
    ? (preferences.value.modelFavorites ?? EMPTY_MODEL_FAVORITES)
    : EMPTY_MODEL_FAVORITES;
  const favoritesLoaded =
    settings !== undefined && (settings.favorites !== null || AsyncResult.isSuccess(preferences));
  const modelFavorites = resolveModelPreferences(settings ?? DEFAULT_SERVER_SETTINGS, {
    favorites: legacyFavorites,
  }).favorites;
  const saveSettings = useAtomCommand(serverEnvironment.updateSettings, "model favorites update");
  useEffect(() => {
    if (
      !props.environmentId ||
      !settings ||
      !AsyncResult.isSuccess(preferences) ||
      connectionGeneration === null ||
      attemptedMigrationGenerations.get(props.environmentId) === connectionGeneration
    )
      return;
    const patch = modelPreferencesMigrationPatch(settings, { favorites: legacyFavorites });
    if (!patch) return;
    attemptedMigrationGenerations.set(props.environmentId, connectionGeneration);
    void saveSettings({ environmentId: props.environmentId, input: { patch } });
  }, [
    connectionGeneration,
    legacyFavorites,
    preferences,
    props.environmentId,
    saveSettings,
    settings,
  ]);
  const favoriteKeys = new Set(
    modelFavorites.map((favorite) => modelFavoriteKey(favorite.provider, favorite.model)),
  );
  const toggleFavorite = async (option: ModelOption) => {
    const environmentId = props.environmentId;
    if (!favoritesLoaded || !environmentId) return;
    const currentSettings = registry.get(environmentServerConfigsAtom).get(environmentId)?.settings;
    if (!currentSettings) return;
    const favorites = resolveModelPreferences(currentSettings, {
      favorites: legacyFavorites,
    }).favorites;
    const key = JSON.stringify([
      environmentId,
      option.selection.instanceId,
      option.selection.model,
    ]);
    const previous = pendingFavorites.current.get(key);
    const previousFavorite =
      previous && (previous.pending || previous.settings.favorites === currentSettings.favorites)
        ? previous.favorite
        : favorites.some(
            (favorite) =>
              favorite.provider === option.selection.instanceId &&
              favorite.model === option.selection.model,
          );
    const pending = { favorite: !previousFavorite, settings: currentSettings, pending: true };
    pendingFavorites.current.set(key, pending);
    void Haptics.selectionAsync();
    const result = await saveSettings({
      environmentId: environmentId,
      input: {
        patch: {
          setModelFavorites: [
            {
              provider: option.selection.instanceId,
              model: option.selection.model,
              favorite: pending.favorite,
            },
          ],
          ...(currentSettings.favorites === null ? { migrateModelPreferences: { favorites } } : {}),
        },
      },
    });
    // A later toggle of the same model replaces this one; only the latest says why it failed.
    if (
      result._tag === "Failure" &&
      !isAtomCommandInterrupted(result) &&
      pendingFavorites.current.get(key) === pending
    )
      Dialog.alert("Favorites not saved", commandFailureText(result));
    if (
      AsyncResult.isSuccess(result) &&
      registry.get(environmentServerConfigsAtom).get(environmentId)?.settings.favorites ===
        currentSettings.favorites
    ) {
      pending.pending = false;
    }
    if (pending.pending && pendingFavorites.current.get(key) === pending) {
      if (
        previous &&
        !previous.pending &&
        registry.get(environmentServerConfigsAtom).get(environmentId)?.settings.favorites ===
          previous.settings.favorites
      ) {
        pendingFavorites.current.set(key, previous);
      } else {
        pendingFavorites.current.delete(key);
      }
    }
  };
  const toggleHidden = (option: ModelOption) => {
    if (
      !settings ||
      !props.environmentId ||
      !option.canHide ||
      pendingHidden.current.has(option.key)
    )
      return;
    pendingHidden.current.add(option.key);
    setPendingHiddenKeys(new Set(pendingHidden.current));
    void Haptics.selectionAsync();
    void saveSettings({
      environmentId: props.environmentId,
      input: {
        patch: {
          setModelsHidden: [
            {
              provider: option.selection.instanceId,
              model: option.selection.model,
              hidden: !option.isHidden,
            },
          ],
        },
      },
    }).then((result) => {
      pendingHidden.current.delete(option.key);
      setPendingHiddenKeys(new Set(pendingHidden.current));
      if (result._tag === "Failure" && !isAtomCommandInterrupted(result))
        Dialog.alert(
          option.isHidden ? "Could not show the model" : "Could not hide the model",
          commandFailureText(result),
        );
    });
  };
  const [showLegacyToggle, setShowLegacyToggle] = useState(false);
  const [favoritesOnly, setFavoritesOnly] = useState(false);
  const [providerFilter, setProviderFilter] = useState<string | null>(null);
  const [searchQuery, setSearchQuery] = useState("");
  const [providerExpansionOverrides, setProviderExpansionOverrides] = useState<ReadonlySet<string>>(
    () => new Set(),
  );
  const matchesSelection = (option: ModelOption) =>
    option.selection.instanceId === props.selectedModel?.instanceId &&
    option.selection.model === props.selectedModel.model;
  const isApplied = (option: ModelOption) =>
    !props.inheritedModelChoice?.selected && matchesSelection(option);
  // The shared picker is also used by bots and schedules. Only thread owners supply a toggle.
  const descriptors = props.optionDescriptors.filter((entry) => entry.id !== "persistenceMode");
  const promptTraits = getPromptControlledTraits(descriptors, props.prompt);
  const findApplied = (groups: ReadonlyArray<ProviderGroup>) =>
    groups.flatMap((group) => group.models).find((option) => matchesSelection(option));
  const appliedModel =
    findApplied(providerGroups) ??
    (config && props.selectedModel
      ? findApplied(
          groupByProvider(
            buildModelOptions(
              serverConfigForCwd(config, props.cwd),
              props.selectedModel,
              props.lockedProviderInstanceId,
              props.projectId,
              true,
            ),
          ),
        )
      : undefined) ??
    null;
  const runtimeModeChoices = runtimeModeChoicesForSupportedModes(
    appliedModel?.supportedRuntimeModes,
  );
  const compatibleRuntimeMode = props.runtimeMode === null ? null : compatibleRuntimeModeForChoices(
    props.runtimeMode,
    runtimeModeChoices,
  );

  const hasLegacyModels = props.providerGroups.some((group) =>
    group.models.some((model) => model.isLegacy),
  );
  const selectModel = (option: ModelOption) => {
    if (props.persistencePending) return false;
    if (isApplied(option)) return true;
    if (!canSelectModel(option, props.providerGroups)) {
      Dialog.alert(
        "Model unavailable",
        "Set up this provider on web or desktop, or select another model.",
      );
      return false;
    }
    void Haptics.selectionAsync();
    props.onSelectModel(
      props.restoreSelection
        ? { ...option, selection: props.restoreSelection(option.selection) }
        : option,
    );
    return true;
  };

  const applyOptionChanges: ThreadSettingsSessionValue["applyOptionChanges"] = (
    changes,
    options,
  ) => {
    if (props.persistencePending || changes.length === 0) return;
    let nextDescriptors: ReadonlyArray<ProviderOptionDescriptor> = descriptors;
    let prompt = props.prompt;
    for (const { id, value } of changes) {
      const descriptor = nextDescriptors.find((entry) => entry.id === id);
      if (!descriptor || id === "persistenceMode") return;
      if (descriptor.type === "select") {
        if (typeof value !== "string" || !descriptor.options.some((option) => option.id === value))
          return;
        const change = getTraitSelectChange(
          { ...promptTraits, descriptors: nextDescriptors },
          descriptor,
          prompt,
          value,
        );
        if (!change) return;
        prompt = change.prompt;
      } else if (typeof value !== "boolean") {
        return;
      }
      nextDescriptors = replaceDescriptorCurrentValue(nextDescriptors, id, value);
    }
    if (prompt !== props.prompt) props.onPromptChange(prompt);
    const next = buildProviderOptionSelectionsFromDescriptors(nextDescriptors) ?? [];
    const mode = props.selectedModel?.options?.find((entry) => entry.id === "persistenceMode");
    props.onUpdateOptionSelections(
      options?.leavePersistence && props.persistence?.enabled
        ? [...next, { id: "persistenceMode", value: false }]
        : mode
          ? [...next, mode]
          : next,
    );
  };
  const applyOptionChange = (id: string, value: string | boolean) =>
    applyOptionChanges([{ id, value }]);

  const toggleProvider = (providerKey: string) => {
    setProviderExpansionOverrides((current) => {
      const next = new Set(current);
      if (!next.delete(providerKey)) {
        next.add(providerKey);
      }
      return next;
    });
  };

  const environmentId = props.environmentId;
  // Like the web picker's open tab: scanning every provider would spawn a probe per provider.
  const scannedInstanceId =
    providerFilter !== null ? ProviderInstanceId.make(providerFilter) : props.providerInstanceId;
  const workspaceScan =
    props.cwd && scannedInstanceId ? { instanceId: scannedInstanceId, cwd: props.cwd } : null;

  const value = {
    persistence: props.persistence,
    environmentId,
    providerInstanceId: props.providerInstanceId,
    providerGroups,
    appliedModel,
    appliedModelSelection: props.selectedModel,
    manageHidden,
    setManageHidden,
    toggleHidden,
    pendingHiddenKeys,
    runtimeMode: props.onUpdateRuntimeMode ? compatibleRuntimeMode : props.runtimeMode,
    runtimeModeChoices,
    onUpdateRuntimeMode: props.onUpdateRuntimeMode,
    interactionMode: props.interactionMode,
    onUpdateInteractionMode: props.onUpdateInteractionMode,
    descriptors,
    promptTraits,
    reportedModelSelection: props.reportedModelSelection ?? null,
    favoriteKeys,
    favoritesLoaded,
    providerExpansionOverrides,
    hasLegacyModels,
    favoritesOnly,
    providerFilter,
    searchQuery,
    showLegacy: showLegacyToggle,
    applyOptionChange,
    applyOptionChanges,
    isApplied,
    selectModel,
    inheritedModelChoice: props.inheritedModelChoice,
    setFavoritesOnly,
    setProviderFilter,
    setSearchQuery,
    setShowLegacy: setShowLegacyToggle,
    toggleProvider,
    toggleFavorite,
    workspaceScan,
  } satisfies ThreadSettingsSessionValue;

  return (
    <ThreadSettingsSessionContext.Provider value={value}>
      {environmentId && workspaceScan ? (
        <ProviderWorkspaceSnapshotScan
          key={workspaceScan.instanceId}
          environmentId={environmentId}
          instanceId={workspaceScan.instanceId}
          cwd={workspaceScan.cwd}
        />
      ) : null}
      {props.children}
    </ThreadSettingsSessionContext.Provider>
  );
}

/** A project's own provider config can add models only its workspace scan lists. */
function ProviderWorkspaceSnapshotScan(props: {
  readonly environmentId: EnvironmentId;
  readonly instanceId: ProviderInstanceId;
  readonly cwd: string;
}) {
  useAtomMount(providerWorkspaceSnapshotRefresh(props));
  return null;
}

export function useThreadSettingsSession() {
  const value = use(ThreadSettingsSessionContext);
  if (!value) {
    throw new Error("useThreadSettingsSession must be used inside ThreadSettingsSessionProvider.");
  }
  return value;
}
