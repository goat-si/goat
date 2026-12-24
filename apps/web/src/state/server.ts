import { diskPressureAtom, storageUsageAtom, scanStorage, cleanUpStorageItems } from "../diskUsage";
// Seam for v1 apps/web/src/state/server.ts + packages/client-runtime/src/state/server.ts (goat 916b5ccc1b2): the
// serverEnvironment members the lifted provider screens use, answered by the GOAT 2 provider port. Each command keeps
// v1's label, input shape ({environmentId, input}) and result schema; results are decoded with the lifted v1 schemas.
import {
  AcpRegistryAcceptUrlAuthResult,
  type StorageCleanupReport,
  AcpRegistryListSessionsResult,
  AcpRegistryManagedBinaryUninstallResult,
  AcpRegistryPrepareResult,
  AcpRegistrySearchResult,
  type AcpRegistryAcceptUrlAuthInput,
  type AcpRegistryListSessionsInput,
  type AcpRegistryManagedBinaryUninstallInput,
  type AcpRegistryPrepareInput,
  type AcpRegistrySearchInput,
  type EditorId,
  type EnvironmentId,
  type ExecutionEnvironmentPlatform,
  type FileManagerRevealKind,
  type ProviderAuthCancelInput,
  type ProviderAuthCompleteInput,
  type ProviderAuthRespondInput,
  type ProviderAuthStartInput,
  ProviderAuthState,
  type ProviderConsumeResetCreditInput,
  type ProviderConsumeResetCreditOutcome,
  type ProviderInstallCancelInput,
  ProviderInstallState,
  type ProviderInstanceId,
  type ProviderSetupInput,
  type ResolvedKeybindingsConfig,
  type ServerProvider,
  ServerProviderUpdatedPayload,
  type ServerProviderUpdateInput,
  type ServerRemoveKeybindingInput,
  type ServerRemoveKeybindingResult,
  ServerSettings,
  ServerSettingsUpdateInput,
  type ServerUpsertKeybindingInput,
  type ServerUpsertKeybindingResult,
} from "@goat2/contracts";
import * as Cause from "effect/Cause";
import * as Schema from "effect/Schema";
import { AsyncResult, Atom, type AtomRegistry } from "effect/reactivity";
import { applyServerSettingsPatch } from "@goat2/shared/serverSettings";
import { officialAcpRegistryIconUrlForAgentId } from "@goat2/contracts";

import { cleanupConfirmingAtom, cleanupReadyAtom, cleanupReportAtom, cleanupRunAtom, respondToCleanupPreview, writeStorageCleanupSettings } from "../worktreeCleanupStore.ts";
import { currentWorkspaceRestorePort, restoreWorkspace, workspaceStatusAtom } from "../workspaceRestore";
import type { ThreadWorkspaceRestoreInput, ThreadWorkspaceRestoreResult, ThreadWorkspaceStatusInput } from "@goat2/contracts";
import type { AtomCommand, AtomCommandResult, EnvironmentAtomCommand } from "~/lib/atomCommands.ts";
import { GOAT2_ENVIRONMENT_ID, localMachineLabel } from "../environment";
import { safeHttpUrl } from "../safeHttpUrl";
import {
  getKeybindingsConfigPath,
  getResolvedKeybindings,
  removeKeybindingRuleHostBacked,
  subscribeKeybindingsConfigPath,
  subscribeResolvedKeybindings,
  upsertKeybindingRuleHostBacked,
} from "../keybindingsStore";
import {
  loadDesktopAvailableEditors,
  readDesktopAvailableEditorsSnapshot,
  type DesktopAvailableEditorsSnapshot,
} from "./shell";
import {
  currentProviderPort,
  decodeServerProviders,
  goat2ProvidersAtom,
  goat2SettingsAtom,
  onProviderPortChange,
  reuseUnchanged,
  reuseUnchangedProviders,
  toServerProvider,
  type Goat2ProviderEntry,
  type Goat2ProviderMethod,
  type Goat2ProviderStream,
} from "../providerPort";
import { webT } from "../i18n/index.ts";

export const EMPTY_SERVER_PROVIDERS: ReadonlyArray<ServerProvider> = [];

/** GOAT 2 (Dev) runs the host on this machine, so the browser's platform is the host's. */
export function goat2Platform(): Goat2ServerConfig["environment"]["platform"] {
  const ua = typeof navigator === "undefined" ? "" : navigator.userAgent;
  const os = /Mac OS X|Macintosh/.test(ua) ? "darwin" : /Windows/.test(ua) ? "windows" : "linux";
  return { os, arch: /arm|aarch64/i.test(ua) ? "arm64" : "x64", machine: os === "darwin" ? "laptop" : "desktop" };
}

interface Target<I> {
  readonly environmentId: EnvironmentId;
  readonly input: I;
}

/** v1 refreshProviders payload (rpc.ts:833-860); GOAT 2 reads instanceId and refreshModels/modelCatalogOnly. */
export interface RefreshProvidersInput {
  readonly instanceId?: ProviderInstanceId;
  readonly cwd?: string;
  readonly fresh?: boolean;
  readonly refreshModels?: boolean;
  readonly modelCatalogOnly?: boolean;
  readonly reloadSecrets?: boolean;
}

const allowed = Atom.family((environmentId: string | null) =>
  Atom.make(environmentId === GOAT2_ENVIRONMENT_ID),
);

function command<I, A>(
  label: string,
  method: Goat2ProviderMethod,
  decode: (value: unknown) => A,
): EnvironmentAtomCommand<Target<I>, A, Error> {
  return {
    label,
    permissionAtom: (environmentId) => allowed(environmentId),
    run: async (_registry, { environmentId, input }): Promise<AtomCommandResult<A, Error>> => {
      if (environmentId !== GOAT2_ENVIRONMENT_ID) {
        return AsyncResult.failure(Cause.fail(new Error("Unknown environment " + environmentId)));
      }
      try {
        return AsyncResult.success(decode(await currentProviderPort().call(method, input)));
      } catch (error) {
        return AsyncResult.failure(Cause.fail(error instanceof Error ? error : new Error(String(error))));
      }
    },
  };
}

const decoder = <S extends Schema.Top>(schema: S) => Schema.decodeUnknownSync(schema as never) as (u: unknown) => S["Type"];

/** The port answers a refresh with the host's entries ({providers: ServerProviderEntry[]}); v1 wants ServerProviders. */
const decodeProvidersPayload = (value: unknown): ServerProviderUpdatedPayload =>
  decoder(ServerProviderUpdatedPayload)({
    providers: decodeServerProviders((value as { providers?: ReadonlyArray<Goat2ProviderEntry> }).providers ?? []),
  });

type SettingsUpdateInput = typeof ServerSettingsUpdateInput.Type;
type InstanceConfig = ServerSettings["providerInstances"][ProviderInstanceId];

/** What the host stores for an instance (set_provider_instance): driver, enablement, name and the ACP registry agent. */
function wireInstance(instanceId: string, inst: InstanceConfig, enabled: boolean) {
  const agentId = inst.driver === "acpRegistry" ? (inst.config as { agentId?: unknown } | undefined)?.agentId : undefined;
  return {
    instanceId, driver: inst.driver, enabled,
    ...(inst.displayName ? { displayName: inst.displayName } : {}),
    ...(typeof agentId === "string" && agentId ? { acpAgentId: agentId } : {}),
  };
}

/** Instance fields beyond the wire ones, with v1's wizard defaults removed: distribution "auto" is the decoding
 * default and registryIconUrl is v1's official icon URL for the agent (contracts acpRegistry.ts:16-23), so neither is
 * lost when the host reports the instance back. */
function extraInstanceFields(inst: InstanceConfig | undefined): string {
  if (!inst) return "{}"; // a new instance may be created when it carries only what the host stores
  const { driver: _d, enabled: _e, displayName: _n, config, ...rest } = inst;
  const extra: Record<string, unknown> = { ...rest };
  if (config && typeof config === "object" && !Array.isArray(config)) {
    const { agentId, distribution, registryIconUrl, ...cfg } = config as Record<string, unknown>;
    if (distribution !== undefined && distribution !== "auto") cfg.distribution = distribution;
    if (registryIconUrl !== undefined && registryIconUrl !== officialAcpRegistryIconUrlForAgentId(typeof agentId === "string" ? agentId : null)) {
      cfg.registryIconUrl = registryIconUrl;
    }
    if (Object.keys(cfg).length) extra.config = cfg;
  } else if (config !== undefined) extra.config = config;
  return JSON.stringify(extra);
}

/**
 * v1 server.updateSettings, applied the way v1's server does (apps/server/src/serverSettings.ts:902, 218-231): the
 * patch through the lifted applyServerSettingsPatch, then the provider-instance mutation. The GOAT 2 host stores only
 * provider instances (set_provider_instance: driver, enablement, name, ACP agent), so a change it cannot keep (any
 * other setting, other instance fields, removing an instance) is refused with what was not saved, and nothing is
 * changed; a change it can keep is sent to the host first and shown only when the host took it.
 */
const updateSettingsCommand: EnvironmentAtomCommand<Target<SettingsUpdateInput>, ServerSettings, Error> = {
  label: "environment-data:server:update-settings",
  permissionAtom: (environmentId) => allowed(environmentId),
  run: async (registry, { environmentId, input }): Promise<AtomCommandResult<ServerSettings, Error>> => {
    if (environmentId !== GOAT2_ENVIRONMENT_ID) {
      return AsyncResult.failure(Cause.fail(new Error("Unknown environment " + environmentId)));
    }
    try {
      // v1 WorktreeCleanupPreviewPanel.tsx:73-80 sends only this storage patch.
      if (input.patch.storageCleanup !== undefined) {
        if (input.providerInstanceMutation || Object.keys(input.patch).length !== 1) throw new Error("A worktree cleanup update cannot be combined with other settings.");
        await writeStorageCleanupSettings(input.patch.storageCleanup);
        const saved = applyServerSettingsPatch(registry.get(goat2SettingsAtom), input.patch);
        registry.set(goat2SettingsAtom, saved);
        return AsyncResult.success(saved);
      }
      // Normalized through the same function (v1 fills derived keys such as idleCompaction on every patch), so only
      // what the patch itself changes counts.
      const start = registry.get(goat2SettingsAtom);
      const current = applyServerSettingsPatch(start, {});
      let next = applyServerSettingsPatch(current, input.patch);
      const mutation = input.providerInstanceMutation;
      const removingId = mutation?.operation === "remove" ? mutation.instanceId : null;
      if (mutation?.operation === "remove") {
        const remaining = { ...next.providerInstances };
        delete remaining[mutation.instanceId];
        next = { ...next, providerInstances: remaining };
      } else if (mutation) {
        next = { ...next, providerInstances: { ...next.providerInstances, [mutation.instanceId]: mutation.instance } };
      }
      const unsaved = Object.keys({ ...current, ...next }).filter(
        (key) => key !== "providerInstances" && JSON.stringify(current[key as keyof ServerSettings]) !== JSON.stringify(next[key as keyof ServerSettings]),
      );
      const ids = [...new Set([...Object.keys(current.providerInstances), ...Object.keys(next.providerInstances)])] as ProviderInstanceId[];
      for (const id of ids) {
        if (!next.providerInstances[id]) {
          if (id !== removingId) unsaved.push(`providerInstances.${id}`);
        } else if (extraInstanceFields(current.providerInstances[id]) !== extraInstanceFields(next.providerInstances[id])) {
          unsaved.push(webT("appError.settingPartlySaved", { setting: `providerInstances.${id}` }));
        }
      }
      if (unsaved.length) throw new Error(webT("appError.settingNotSaved", { settings: unsaved.join(", ") }));
      const touched: ProviderInstanceId[] = [];
      const removed: ProviderInstanceId[] = [];
      // Every instance a provider frame changes while this write is out, even one later changed back.
      const movedByFrames = new Set<string>();
      let seen = start;
      const unwatch = registry.subscribe(goat2SettingsAtom, (s) => {
        for (const id of ids) {
          if (JSON.stringify(s.providerInstances[id]) !== JSON.stringify(seen.providerInstances[id])) movedByFrames.add(id);
        }
        seen = s;
      });
      try {
        if (removingId !== null) {
          // hostProviderPort.ts serves goat2.deleteProviderInstance -> delete_provider_instance.
          const deleteCall = currentProviderPort().call as unknown as (
            method: "goat2.deleteProviderInstance",
            payload: { readonly instanceId: string },
          ) => Promise<unknown>;
          await deleteCall("goat2.deleteProviderInstance", { instanceId: removingId });
          removed.push(removingId);
        }
        for (const id of ids) {
          if (id === removingId) continue;
          const before = current.providerInstances[id];
          const after = next.providerInstances[id];
          if (!after) continue;
          const now = wireInstance(id, after, after.enabled !== false);
          const was = before ? wireInstance(id, before, before.enabled !== false) : null;
          if (JSON.stringify(now) === JSON.stringify(was)) continue;
          await currentProviderPort().call("goat2.setProviderInstance", now);
          touched.push(id);
        }
      } finally {
        unwatch();
      }
      // Provider frames may have updated the settings while the host answered; keep them. An instance this write sent
      // is laid on top only if no frame touched it meanwhile; if one did, the frames are the host's newer word on it.
      const latest = registry.get(goat2SettingsAtom);
      const untouchedSet = touched.filter((id) => !movedByFrames.has(id)
        && JSON.stringify(latest.providerInstances[id]) === JSON.stringify(start.providerInstances[id]));
      const untouchedRemoved = removed.filter((id) => !movedByFrames.has(id)
        && JSON.stringify(latest.providerInstances[id]) === JSON.stringify(start.providerInstances[id]));
      let saved = latest;
      if (untouchedSet.length > 0 || untouchedRemoved.length > 0) {
        const nextInstances: Record<string, InstanceConfig> = { ...latest.providerInstances };
        for (const id of untouchedSet) {
          const inst = next.providerInstances[id];
          if (inst) nextInstances[id] = inst;
        }
        for (const id of untouchedRemoved) {
          delete nextInstances[id];
        }
        saved = {
          ...latest,
          providerInstances: nextInstances as ServerSettings["providerInstances"],
        };
      }
      registry.set(goat2SettingsAtom, saved);
      return AsyncResult.success(saved);
    } catch (error) {
      return AsyncResult.failure(Cause.fail(error instanceof Error ? error : new Error(String(error))));
    }
  },
};

/** v1 createEnvironmentRpcSubscriptionAtomFamily: follows a port stream, keyed by the JSON of its target. */
function subscription<I, A>(label: string, method: Goat2ProviderStream, decode: (value: unknown) => A) {
  const family = Atom.family((key: string) =>
    Atom.make((get): AsyncResult.AsyncResult<A, Error> => {
      const target = JSON.parse(key) as Target<I>;
      let stop = () => {};
      const attach = () => {
        stop();
        try {
          stop = currentProviderPort().watch(method, target.input, (value) => {
            try {
              get.setSelf(AsyncResult.success(decode(value)));
            } catch (error) {
              get.setSelf(AsyncResult.failure(Cause.fail(error instanceof Error ? error : new Error(String(error)))));
            }
          });
        } catch {
          stop = () => {};
        }
      };
      const off = onProviderPortChange(attach);
      attach();
      get.addFinalizer(() => {
        off();
        stop();
      });
      return AsyncResult.initial(true);
    }).pipe(Atom.withLabel(label)),
  );
  return (target: Target<I>) => family(JSON.stringify(target));
}

/** v1 createEnvironmentRpcQueryAtomFamily: one port call per target, refreshable. */
function query<I, A>(label: string, method: Goat2ProviderMethod, decode: (value: unknown) => A) {
  const family = Atom.family((key: string) =>
    Atom.make((get): AsyncResult.AsyncResult<A, Error> => {
      const target = JSON.parse(key) as Target<I>;
      let live = true;
      get.addFinalizer(() => {
        live = false;
      });
      void (async () => {
        try {
          const value = decode(await currentProviderPort().call(method, target.input));
          if (live) get.setSelf(AsyncResult.success(value));
        } catch (error) {
          if (live) get.setSelf(AsyncResult.failure(Cause.fail(error instanceof Error ? error : new Error(String(error)))));
        }
      })();
      return AsyncResult.initial(true);
    }).pipe(Atom.withLabel(label)),
  );
  return (target: Target<I>) => family(JSON.stringify(target));
}

const EMPTY_PROVIDERS_ATOM = Atom.make<ReadonlyArray<ServerProvider> | null>(null).pipe(
  Atom.withLabel("environment-data:server:providers-ignoring-checked-at:empty"),
);
const EMPTY_AVAILABLE_EDITORS_ATOM = Atom.make<ReadonlyArray<EditorId> | null>(null).pipe(
  Atom.withLabel("environment-data:server:available-editors:empty"),
);
const EMPTY_KEYBINDINGS_ATOM = Atom.make<ResolvedKeybindingsConfig | null>(null).pipe(
  Atom.withLabel("environment-data:server:keybindings:empty"),
);
const FALSE_REVEAL_IN_FILE_MANAGER_ATOM = Atom.make(false).pipe(
  Atom.withLabel("environment-data:server:shell-reveal-in-file-manager:empty"),
);

const providersValueAtom = Atom.family((environmentId: EnvironmentId) =>
  Atom.make((get) => (environmentId === GOAT2_ENVIRONMENT_ID ? get(goat2ProvidersAtom) : null)),
);

const localProvidersIgnoringCheckedAtAtom = (() => {
  const previousByRegistry = new WeakMap<
    AtomRegistry.AtomRegistry,
    ReadonlyArray<ServerProvider> | null
  >();
  return Atom.make((get): ReadonlyArray<ServerProvider> | null => {
    const next = get(goat2ProvidersAtom);
    if (next === null) {
      previousByRegistry.set(get.registry, null);
      return null;
    }
    const previous = previousByRegistry.get(get.registry);
    const reused =
      previous !== undefined && previous !== null
        ? reuseUnchangedProviders(previous, next)
        : next;
    previousByRegistry.set(get.registry, reused);
    return reused;
  }).pipe(
    Atom.withLabel(
      `environment-data:server:providers-ignoring-checked-at:${GOAT2_ENVIRONMENT_ID}`,
    ),
  );
})();

const providersIgnoringCheckedAtAtom = (environmentId: EnvironmentId | null) =>
  environmentId === GOAT2_ENVIRONMENT_ID
    ? localProvidersIgnoringCheckedAtAtom
    : EMPTY_PROVIDERS_ATOM;

const settingsValueAtom = Atom.family((environmentId: EnvironmentId) =>
  Atom.make((get) => (environmentId === GOAT2_ENVIRONMENT_ID ? get(goat2SettingsAtom) : null)),
);

/** v1 ServerConfig fields the lifted screens read; desktop editor/reveal capabilities come from window.goat2Desktop (shell.ts). */
export interface Goat2ServerConfig {
  readonly availableEditors?: ReadonlyArray<EditorId> | undefined;
  /** Resolved keybindings merged from DEFAULT_RESOLVED_KEYBINDINGS + local custom overrides (W6-W4). */
  readonly keybindings?: ResolvedKeybindingsConfig | undefined;
  /** Host-backed keybindings.json path when a host bridge is attached, or null when local-only. */
  readonly keybindingsConfigPath?: string | null | undefined;
  readonly newProjectsRoot?: string | null;
  readonly threadFind?: boolean;
  readonly environment: {
    readonly environmentId: EnvironmentId;
    readonly label: string;
    readonly platform: ExecutionEnvironmentPlatform;
    /** v1 ServerCapabilities the provider screens read; GOAT 2 has no project overrides or write preconditions. */
    readonly capabilities: {
      readonly storageUsage?: boolean;
      readonly storageScan?: boolean;
      readonly modelCatalogRefresh: boolean;
      readonly projectProviderInstanceOverrides: boolean;
      readonly providerInstancePreconditions: boolean;
      readonly projectSettingsOverrides?: boolean | undefined;
      readonly pullRequests?: boolean;
      readonly threadPullRequests?: boolean;
      readonly projectCloneTracking?: boolean;
      readonly memory?: { readonly protocolVersion?: number } | null;
      readonly worktreeRestore?: boolean;
    };
  };
  readonly providers: ReadonlyArray<ServerProvider>;
  readonly settings: ServerSettings;
  /** True when Electron desktop preload exposes revealInFinder (FilePreviewPanel "Reveal in Finder"). */
  readonly shellRevealInFileManager?: boolean | undefined;
  readonly shellRevealInFileManagerKind?: FileManagerRevealKind | undefined;
}

function sameDesktopEditorsSnapshot(
  left: DesktopAvailableEditorsSnapshot,
  right: DesktopAvailableEditorsSnapshot,
): boolean {
  return (
    left.revealKind === right.revealKind &&
    left.editors.length === right.editors.length &&
    left.editors.every((editor, index) => editor === right.editors[index])
  );
}

function hasDesktopRevealInFinder(): boolean {
  return typeof window !== "undefined" && typeof window.goat2Desktop?.revealInFinder === "function";
}

const desktopEditorsSnapshotAtom: Atom.Atom<DesktopAvailableEditorsSnapshot> = Atom.make(
  (get): DesktopAvailableEditorsSnapshot => {
    const initial = readDesktopAvailableEditorsSnapshot();
    let live = true;
    get.addFinalizer(() => {
      live = false;
    });
    void loadDesktopAvailableEditors().then((loaded) => {
      if (!live) return;
      if (!sameDesktopEditorsSnapshot(initial, loaded)) {
        get.setSelf(loaded);
      }
    });
    return initial;
  },
).pipe(Atom.withLabel("goat2:desktop-editors"));

/** Reactive resolved keybindings atom, backed by local cache and optional host sync. */
export const primaryServerKeybindingsAtom: Atom.Atom<ResolvedKeybindingsConfig> = Atom.make(
  (get): ResolvedKeybindingsConfig => {
    const unsubscribe = subscribeResolvedKeybindings((next) => {
      get.setSelf(next);
    });
    get.addFinalizer(() => {
      unsubscribe();
    });
    return getResolvedKeybindings();
  },
).pipe(Atom.keepAlive, Atom.withLabel("goat2:keybindings"));

/** Reactive host keybindings.json config path atom (null when local-only). */
export const primaryServerKeybindingsConfigPathAtom: Atom.Atom<string | null> = Atom.make(
  (get): string | null => {
    const unsubscribe = subscribeKeybindingsConfigPath((next) => {
      get.setSelf(next);
    });
    get.addFinalizer(() => {
      unsubscribe();
    });
    return getKeybindingsConfigPath();
  },
).pipe(Atom.keepAlive, Atom.withLabel("goat2:keybindings-config-path"));

const upsertKeybindingCommand: EnvironmentAtomCommand<
  Target<ServerUpsertKeybindingInput>,
  ServerUpsertKeybindingResult,
  Error
> = {
  label: "environment-data:server:upsert-keybinding",
  permissionAtom: (environmentId) => allowed(environmentId),
  run: async (_registry, { environmentId, input }): Promise<AtomCommandResult<ServerUpsertKeybindingResult, Error>> => {
    if (environmentId !== GOAT2_ENVIRONMENT_ID) {
      return AsyncResult.failure(Cause.fail(new Error("Unknown environment " + environmentId)));
    }
    const result = await upsertKeybindingRuleHostBacked(input);
    if (!result.ok) {
      return AsyncResult.failure(Cause.fail(new Error(result.error)));
    }
    return AsyncResult.success({ keybindings: result.keybindings, issues: [] });
  },
};

const removeKeybindingCommand: EnvironmentAtomCommand<
  Target<ServerRemoveKeybindingInput>,
  ServerRemoveKeybindingResult,
  Error
> = {
  label: "environment-data:server:remove-keybinding",
  permissionAtom: (environmentId) => allowed(environmentId),
  run: async (_registry, { environmentId, input }): Promise<AtomCommandResult<ServerRemoveKeybindingResult, Error>> => {
    if (environmentId !== GOAT2_ENVIRONMENT_ID) {
      return AsyncResult.failure(Cause.fail(new Error("Unknown environment " + environmentId)));
    }
    const result = await removeKeybindingRuleHostBacked(input);
    if (!result.ok) {
      return AsyncResult.failure(Cause.fail(new Error(result.error)));
    }
    return AsyncResult.success({ keybindings: result.keybindings, issues: [] });
  },
};

const localAvailableEditorsAtom = Atom.make(
  (get): ReadonlyArray<EditorId> | null => get(desktopEditorsSnapshotAtom).editors,
).pipe(
  Atom.withEquality(
    (a: ReadonlyArray<EditorId> | null, b: ReadonlyArray<EditorId> | null) =>
      a === b ||
      (a !== null &&
        b !== null &&
        a.length === b.length &&
        a.every((editor, index) => editor === b[index])),
  ),
  Atom.withLabel(`environment-data:server:available-editors:${GOAT2_ENVIRONMENT_ID}`),
);

const availableEditorsAtom = (environmentId: EnvironmentId | null) =>
  environmentId === GOAT2_ENVIRONMENT_ID ? localAvailableEditorsAtom : EMPTY_AVAILABLE_EDITORS_ATOM;

const localKeybindingsAtom = Atom.make(
  (get): ResolvedKeybindingsConfig | null => get(primaryServerKeybindingsAtom),
).pipe(Atom.withLabel(`environment-data:server:keybindings:${GOAT2_ENVIRONMENT_ID}`));

const keybindingsAtom = (environmentId: EnvironmentId | null) =>
  environmentId === GOAT2_ENVIRONMENT_ID ? localKeybindingsAtom : EMPTY_KEYBINDINGS_ATOM;

const localShellRevealInFileManagerAtom = Atom.make((get): boolean => {
  // Re-evaluate alongside desktop editor bridge initialization without depending on providers/settings.
  void get(desktopEditorsSnapshotAtom);
  return hasDesktopRevealInFinder();
}).pipe(
  Atom.withLabel(`environment-data:server:shell-reveal-in-file-manager:${GOAT2_ENVIRONMENT_ID}`),
);

const shellRevealInFileManagerAtom = (environmentId: EnvironmentId | null) =>
  environmentId === GOAT2_ENVIRONMENT_ID
    ? localShellRevealInFileManagerAtom
    : FALSE_REVEAL_IN_FILE_MANAGER_ATOM;

const EMPTY_CONFIG_ATOM = Atom.make<Goat2ServerConfig | null>(null).pipe(
  Atom.withLabel("environment-data:server:config:empty"),
);

const configValueAtom = (() => {
  const previousByRegistry = new WeakMap<AtomRegistry.AtomRegistry, Goat2ServerConfig | null>();
  const localConfigAtom = Atom.make((get): Goat2ServerConfig | null => {
    const providers = get(providersIgnoringCheckedAtAtom(GOAT2_ENVIRONMENT_ID));
    if (providers === null) {
      previousByRegistry.set(get.registry, null);
      return null;
    }
    const desktopEditors = get(desktopEditorsSnapshotAtom);
    const revealInFileManager = hasDesktopRevealInFinder();
    const next: Goat2ServerConfig = {
      availableEditors: desktopEditors.editors,
      environment: {
        environmentId: GOAT2_ENVIRONMENT_ID,
        label: localMachineLabel(),
        platform: goat2Platform(),
        capabilities: {
          projectCloneTracking: true,
          storageUsage: true,
          // GOAT 2 reads free space from host_status but has no storage scan / clean-up command (mirrors SettingsScopeContext.tsx:75).
          storageScan: false,
          modelCatalogRefresh: true,
          projectProviderInstanceOverrides: false,
          providerInstancePreconditions: false,
          worktreeRestore: get(cleanupReadyAtom),
        },
      },
      keybindings: get(primaryServerKeybindingsAtom),
      keybindingsConfigPath: get(primaryServerKeybindingsConfigPathAtom),
      providers,
      settings: get(goat2SettingsAtom),
      shellRevealInFileManager: revealInFileManager,
      ...(revealInFileManager && desktopEditors.revealKind !== null
        ? { shellRevealInFileManagerKind: desktopEditors.revealKind }
        : {}),
    };
    const previous = previousByRegistry.get(get.registry);
    const reused = previous !== undefined && previous !== null ? reuseUnchanged(previous, next) : next;
    previousByRegistry.set(get.registry, reused);
    return reused;
  });
  return (environmentId: EnvironmentId | null) =>
    environmentId === GOAT2_ENVIRONMENT_ID ? localConfigAtom : EMPTY_CONFIG_ATOM;
})();

// wp7 (TimelineUserMessageRow): automation prompts look up their scheduled task; GOAT 2 has no scheduled tasks, so the
// query stays empty (v1 shows the prompt text then).
const NO_SCHEDULED_TASKS = Atom.make(AsyncResult.initial<{ readonly tasks: ReadonlyArray<{ readonly id: string; readonly title: string }> }, never>(false));

// Lane F, gap G6 (decision inbox): durable decisions and targeted approval handoffs come from v1's decision feed, which
// GOAT 2 does not have yet (lane C's inbox feed, structure/71 I-9). The lifted inbox only reaches these for feed items or
// a targeted handoff route, neither of which GOAT 2 produces: answering fails with the reason, and a targeted handoff
// stays v1's initial (not loaded) result.
// eslint-disable-next-line @typescript-eslint/no-explicit-any
const NO_TARGETED_HANDOFF: Atom.Atom<AsyncResult.AsyncResult<{ readonly item: any }, never>> = Atom.make(AsyncResult.initial());
const noDecisionFeed = new Error("Decisions without a thread are not in GOAT 2 yet.");
const answerDecisionCommand: AtomCommand<{ readonly environmentId: EnvironmentId; readonly input: unknown }, never, Error> = {
  label: "environment-data:server:answer-decision",
  run: async () => AsyncResult.failure(Cause.fail(noDecisionFeed)),
};
const noResetCredit = new Error("Reset credits are not available in GOAT 2 yet.");
const consumeResetCreditCommand: AtomCommand<
  { readonly environmentId: EnvironmentId; readonly input: ProviderConsumeResetCreditInput },
  { readonly outcome: ProviderConsumeResetCreditOutcome; readonly warning?: string },
  Error
> = {
  label: "environment-data:server:consume-reset-credit",
  run: async () => AsyncResult.failure(Cause.fail(noResetCredit)),
};

const cleanupPermission = Atom.family((environmentId: string | null) => Atom.make((get) => environmentId === GOAT2_ENVIRONMENT_ID && get(cleanupReadyAtom)));
const respondCleanup: EnvironmentAtomCommand<Target<{ previewId: string; response: "seen" | "confirm" }>, StorageCleanupReport | null, Error> = {
  label: "environment-data:server:respond-worktree-cleanup-preview",
  permissionAtom: (environmentId) => cleanupPermission(environmentId),
  run: async (_registry, { environmentId, input }) => {
    try {
      if (environmentId !== GOAT2_ENVIRONMENT_ID) throw new Error("Unknown environment " + environmentId);
      await respondToCleanupPreview(input);
      return AsyncResult.success(null);
    } catch (error) {
      return AsyncResult.failure(Cause.fail(error instanceof Error ? error : new Error(String(error))));
    }
  },
};

export const serverEnvironment = {
  diskPressure: (target: Target<object>) => diskPressureAtom(target.environmentId),
  storageUsage: (_target: Target<object>) => storageUsageAtom(),
  scanStorage,
  cleanUpStorageItems,
  threadWorkspaceStatus: (target: Target<ThreadWorkspaceStatusInput>) => workspaceStatusAtom(target.environmentId, target.input.threadId),
  restoreThreadWorkspace: {
    label: "environment-data:server:restore-thread-workspace",
    permissionAtom: (environmentId: string | null) => allowed(environmentId),
    run: async (_registry: unknown, { environmentId, input }: Target<ThreadWorkspaceRestoreInput>): Promise<AtomCommandResult<ThreadWorkspaceRestoreResult, Error>> => {
      try {
        if (environmentId !== GOAT2_ENVIRONMENT_ID) throw new Error("Unknown environment " + environmentId);
        return AsyncResult.success(await restoreWorkspace(currentWorkspaceRestorePort(), input.threadId, input.mode));
      } catch (error) {
        return AsyncResult.failure(Cause.fail(error instanceof Error ? error : new Error(String(error))));
      }
    },
  },
  storageCleanupReport: (_target: Target<object>) => cleanupReportAtom,
  respondWorktreeCleanupPreview: respondCleanup,
  /** GOAT 2: true while this preview's "Clean up now" runs, or while the host reports any cleanup run going. */
  worktreeCleanupConfirming: (target: Target<{ previewId: string }>) => cleanupConfirmingAtom(target.input.previewId),
  /** GOAT 2 (lane WC): the host's running cleanup run and its progress, else null. */
  worktreeCleanupRun: (_target: Target<object>) => cleanupRunAtom,
  targetedHandoff: (_read: unknown) => NO_TARGETED_HANDOFF,
  answerDecision: answerDecisionCommand,
  consumeResetCredit: consumeResetCreditCommand,
  scheduledTasksLive: (_input: { readonly environmentId: EnvironmentId; readonly input: object }) => NO_SCHEDULED_TASKS,
  configValueAtom,
  providersValueAtom,
  providersIgnoringCheckedAtAtom,
  availableEditorsAtom,
  keybindingsAtom,
  shellRevealInFileManagerAtom,
  settingsValueAtom,
  refreshProviders: command<RefreshProvidersInput, ServerProviderUpdatedPayload>(
    "environment-data:server:refresh-providers",
    "server.refreshProviders",
    decodeProvidersPayload,
  ),
  updateProvider: command<ServerProviderUpdateInput, ServerProviderUpdatedPayload>(
    "environment-data:server:update-provider",
    "server.updateProvider",
    decodeProvidersPayload,
  ),
  updateSettings: updateSettingsCommand,
  upsertKeybinding: upsertKeybindingCommand,
  removeKeybinding: removeKeybindingCommand,
  providerAuthState: subscription<ProviderSetupInput, ProviderAuthState>(
    "environment-data:provider:auth-state",
    "providerAuth.subscribe",
    decoder(ProviderAuthState),
  ),
  startProviderAuth: command<ProviderAuthStartInput, ProviderAuthState>(
    "environment-data:provider:auth-start",
    "providerAuth.start",
    decoder(ProviderAuthState),
  ),
  respondProviderAuth: command<ProviderAuthRespondInput, ProviderAuthState>(
    "environment-data:provider:auth-respond",
    "providerAuth.respond",
    decoder(ProviderAuthState),
  ),
  completeProviderAuth: command<ProviderAuthCompleteInput, ProviderAuthState>(
    "environment-data:provider:auth-complete",
    "providerAuth.complete",
    decoder(ProviderAuthState),
  ),
  cancelProviderAuth: command<ProviderAuthCancelInput, ProviderAuthState>(
    "environment-data:provider:auth-cancel",
    "providerAuth.cancel",
    decoder(ProviderAuthState),
  ),
  logoutProviderAuth: command<ProviderSetupInput, ProviderAuthState>(
    "environment-data:provider:auth-logout",
    "providerAuth.logout",
    decoder(ProviderAuthState),
  ),
  providerInstallState: subscription<ProviderSetupInput, ProviderInstallState>(
    "environment-data:provider:install-state",
    "providerInstall.subscribe",
    decoder(ProviderInstallState),
  ),
  startProviderInstall: command<ProviderSetupInput, ProviderInstallState>(
    "environment-data:provider:install-start",
    "providerInstall.start",
    decoder(ProviderInstallState),
  ),
  cancelProviderInstall: command<ProviderInstallCancelInput, ProviderInstallState>(
    "environment-data:provider:install-cancel",
    "providerInstall.cancel",
    decoder(ProviderInstallState),
  ),
  removeProviderInstallation: command<ProviderSetupInput, ProviderInstallState>(
    "environment-data:provider:install-remove",
    "providerInstall.remove",
    decoder(ProviderInstallState),
  ),
  searchAcpRegistry: query<AcpRegistrySearchInput, AcpRegistrySearchResult>(
    "environment-data:server:acp-registry:search",
    "server.searchAcpRegistry",
    (value) => {
      const decoded = decoder(AcpRegistrySearchResult)(value);
      return {
        ...decoded,
        agents: decoded.agents.map((agent) => ({
          ...agent,
          website: safeHttpUrl(agent.website),
          repository: safeHttpUrl(agent.repository),
        })),
      };
    },
  ),
  prepareAcpRegistryAgent: command<AcpRegistryPrepareInput, AcpRegistryPrepareResult>(
    "environment-data:server:acp-registry:prepare",
    "server.prepareAcpRegistryAgent",
    decoder(AcpRegistryPrepareResult),
  ),
  uninstallAcpRegistryManagedBinary: command<
    AcpRegistryManagedBinaryUninstallInput,
    AcpRegistryManagedBinaryUninstallResult
  >(
    "environment-data:server:acp-registry:uninstall-managed-binary",
    "server.uninstallAcpRegistryManagedBinary",
    decoder(AcpRegistryManagedBinaryUninstallResult),
  ),
  acceptAcpRegistryUrlAuth: command<AcpRegistryAcceptUrlAuthInput, AcpRegistryAcceptUrlAuthResult>(
    "environment-data:server:acp-registry:accept-url-auth",
    "server.acceptAcpRegistryUrlAuth",
    decoder(AcpRegistryAcceptUrlAuthResult),
  ),
  listAcpRegistrySessions: command<AcpRegistryListSessionsInput, AcpRegistryListSessionsResult>(
    "environment-data:server:acp-registry:list-sessions",
    "server.listAcpRegistrySessions",
    decoder(AcpRegistryListSessionsResult),
  ),
};

/** G20 (lifted CommandPaletteThreadItems): primary environment's provider list, ignoring check-stamp-only ticks. */
export const primaryServerProvidersAtom: Atom.Atom<ReadonlyArray<ServerProvider>> = Atom.make(
  (get) => get(providersIgnoringCheckedAtAtom(GOAT2_ENVIRONMENT_ID)) ?? EMPTY_SERVER_PROVIDERS,
);
