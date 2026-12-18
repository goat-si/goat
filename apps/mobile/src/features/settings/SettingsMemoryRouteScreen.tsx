import { LegendList } from "@legendapp/list/react-native";
import { NativeHeaderTopInset } from "../../native/NativeHeaderTopInset";
import { NativeScrollView } from "../../native/NativeScrollViewMarker";
import { MemoryListRow } from "./MemoryListRow";
import { MobileMemoryMoveControl } from "./MemoryMoveControl";
import { MemoryConversationSettings, useMemoryLifetime } from "./MemoryGenerationSettings";
import {
  MobileMemoryOriginPicker,
  MemoryProvenanceBadge,
  MobileMemorySuggestions,
  useMobileMemoryBatch,
} from "./MemoryErgonomics";
import type { ScopedThreadRef } from "@goat2/contracts";
import { useSelectWorkspaceDetail } from "../workspace/useSelectWorkspaceDetail";
import { RegistryContext, useAtomValue } from "@effect/atom-react";
import { useNavigation, useFocusEffect, type StaticScreenProps } from "@react-navigation/native";
import {
  AuthMemoryReadScope,
  AuthOrchestrationReadScope,
  MemoryId,
  ProjectId,
  MemoryOperationId,
  supportsMemoryProtocol,
  type EnvironmentId,
  type MemoryItem,
  type MemoryScope,
  type MemorySpaceId,
  type MemorySyncStatus,
  type MemoryReadSourceInput,
  type MemoryHistoryPage,
  type MemoryRevisionId,
  type MemoryRevertResolutionInput,
  type MemoryRevertResult,
  type MemoryForgetInput,
  type MemoryProjectBinding,
} from "@goat2/contracts";
import {
  presentMemoryItem,
  presentMemoryResolution,
  presentMemoryRevertResult,
  presentMemoryRevert,
  memoryLocalSpace,
  presentMemoryReport,
  presentMemoryStorage,
  memoryHoldRefreshDelayMs,
  presentMemoryProcessing,
  isMemoryReportRetryCandidate,
  presentMemoryReportReset,
  MEMORY_FORGET_NOTICE,
} from "@goat2/client-runtime/memory-presentation";
import { configuredMemoryModelSelection } from "@goat2/shared/serverSettings";
import type { Goat2MemoryClient } from "../../connection/goat2RuntimeBridge";
import { GOAT2_MEMORY_METHODS } from "@goat2/client/memory";
import * as Effect from "effect/Effect";
import * as Stream from "effect/Stream";
import {
  memoryBrowseInput,
  memoryMoveCandidate,
  memoryMoveCandidateCurrent,
  memorySearchInput,
  memoryProjectScope,
} from "@goat2/client-runtime/memory-browsing";
import { memoryScopeLabel, presentMemoryPage } from "@goat2/client/memory-browsing";
import { AsyncResult } from "effect/reactivity";
import * as Option from "effect/Option";
import {
  use,
  useCallback,
  useContext,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type ReactNode,
} from "react";
import { AppState, Platform, Pressable, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { runWithFinally } from "../../lib/asyncFinally";
import { useHardwareBack } from "../../lib/backHandler";
import { AppText as Text } from "../../components/ui/AppText";
import { Menu } from "../../components/ui/Menu";
import { ScreenScrollView, ScreenScrollViewBottomInset } from "../../components/ui/ScreenScrollView";
import { SheetHeader } from "../../components/ui/SheetHeader";
import { memoryEnvironment as memory } from "../../state/memory";
import { useProjects } from "../../state/entities";
import { serverEnvironment } from "../../state/server";
import { environmentSession, useEnvironmentScope, readEnvironmentScope } from "../../state/session";
import { useAtomCommand } from "../../state/use-atom-command";
import { useSavedRemoteConnections } from "../../state/use-remote-environment-registry";
import { SettingsScreen } from "./components/SettingsScreen";
import { formatSettingsError } from "./components/settingsErrorCopy";
import { SettingsSection } from "./components/SettingsSection";
import { MemorySyncDiagnostics } from "./MemorySyncDiagnostics";
import { MemoryImportSettings } from "./MemoryImportSettings";
import { MemoryProjectSettings } from "./MemoryProjectSettings";
import { MemoryProjectPicker } from "./MemoryProjectPicker";
import { MemoryAdministration } from "./MemorySharingSettings";
import { SettingsSwitchRow } from "./components/SettingsSwitchRow";
import { removeGoat2MemoryWithUndo, undoGoat2MemoryRemove, watchGoat2MemorySnapshots, withGoat2MemoryHistory } from "./Goat2Memory";
import type { MemoryV2Actions, MemoryV2Snapshot } from "./MemoryV2Screen";
import { useGoat2MemorySettings } from "./useGoat2MemorySettings";
import { useFormattingLocale, useSafeGT, type SafeGTFn } from "../../i18n/safeGT";
import { SettingsRow } from "./components/SettingsRow";
import {
  Action,
  Copy,
  Field,
  failureMessage,
  failureMessageWithFallback,
  operationId,
  MemoryConfirmation,
} from "./memoryScreenParts";
import { MemoryEditor, MemoryEditRecovery } from "./MemoryEditor";
import {
  MemorySubHeaderContext,
  useMemorySubHeader,
  type MemorySubHeader,
  type MemorySubHeaderRegistry,
} from "./memorySubHeaderContext";
import { MemoryV2Screen } from "./MemoryV2Screen";
import { claimMemoryUndo, clearQueuedMemoryUndo, memoryUndoSnapshot, releaseMemoryUndo, subscribeMemoryUndo } from "./memoryUndoQueue";
import { memorySaveMessage } from "@goat2/client-runtime/state/memory";
import { memoryBodyGapNotice, useMemoryEditSession } from "./useMemoryEditSession";
import { MemoryEnvironmentEntry } from "./SettingsMemoryEntryPoints";
import {
  memoryExpectedHeads,
  memoryScopeForSelection,
  validateMemoryDestination,
  type MemoryScreenParams,
} from "./SettingsMemoryRouteScreen.logic";

const PAGE_SIZE = 30;
function formatMemoryTime(value: string | null, gt: SafeGTFn, locale: string) {
  if (!value) return gt("Unavailable");
  const date = new Date(value);
  return Number.isNaN(date.getTime())
    ? gt("Unavailable")
    : date.toLocaleString(locale, {
        month: "short",
        day: "numeric",
        hour: "numeric",
        minute: "2-digit",
      });
}
export function SettingsMemoryRouteScreen({
  route,
}: StaticScreenProps<MemoryScreenParams | undefined>) {
  const gt = useSafeGT();
  const params = route.params;
  const [subHeaders, setSubHeaders] = useState<ReadonlyArray<{ readonly id: symbol; readonly entry: MemorySubHeader }>>([]);
  const subHeaderRegistry = useMemo<MemorySubHeaderRegistry>(
    () => ({
      push: (id, entry) => {
        setSubHeaders((prev) => [...prev.filter((item) => item.id !== id), { id, entry }]);
      },
      update: (id, entry) => {
        setSubHeaders((prev) =>
          prev.map((item) => (item.id === id ? { id, entry } : item)),
        );
      },
      pop: (id) => {
        setSubHeaders((prev) => prev.filter((item) => item.id !== id));
      },
    }),
    [],
  );
  const activeSubHeader = subHeaders.at(-1)?.entry ?? null;
  if (!validateMemoryDestination(params))
    return (
      <SettingsScreen title={gt("Memory")}>
        <ScreenScrollView>
          <Copy>{gt("This memory link is invalid. Open Memory from Settings.")}</Copy>
        </ScreenScrollView>
      </SettingsScreen>
    );
  return (
    <MemorySubHeaderContext.Provider value={subHeaderRegistry}>
      <SettingsScreen
        subViewHost
        title={activeSubHeader?.title ?? gt("Memory")}
        onBack={activeSubHeader?.onBack}
        backAccessibilityLabel={activeSubHeader?.backLabel}
      >
        {params?.environmentId ? (
          <MemoryEnvironment
            key={JSON.stringify(params)}
            params={params as MemoryScreenParams & { environmentId: EnvironmentId }}
          />
        ) : (
          <MemoryChooser />
        )}
      </SettingsScreen>
    </MemorySubHeaderContext.Provider>
  );
}
function MemoryChooser() {
  const gt = useSafeGT();
  const insets = useSafeAreaInsets();
  const dockInset = use(ScreenScrollViewBottomInset);
  const { savedConnectionsById } = useSavedRemoteConnections();
  return (
    <LegendList
      // Entry rows hold no state of their own: their hooks follow the environment they are given.
      recycleItems
      // One settings row with its icon and label.
      estimatedItemSize={64}
      renderScrollComponent={Platform.OS === "ios" ? NativeScrollView : undefined}
      contentInsetAdjustmentBehavior="automatic"
      contentContainerStyle={
        Platform.OS === "android"
          ? { paddingBottom: Math.max(insets.bottom + 24, dockInset) }
          : undefined
      }
      data={Object.values(savedConnectionsById)}
      keyExtractor={(connection) => connection.environmentId}
      renderItem={({ item }) => <MemoryEnvironmentEntry environmentId={item.environmentId} />}
      ListHeaderComponent={<Copy>{gt("Choose the environment whose memory you want to manage.")}</Copy>}
      ListFooterComponent={<Copy>{gt("Missing an environment? Connect it or update its server to use Memory.")}</Copy>}
    />
  );
}

function MemoryEnvironment({
  params,
}: {
  readonly params: MemoryScreenParams & { environmentId: EnvironmentId };
}) {
  const gt = useSafeGT();
  const { environmentId } = params;
  const config = useAtomValue(serverEnvironment.configValueAtom(environmentId));
  const session = useAtomValue(environmentSession.preparedConnectionValueAtom(environmentId));
  const [connectionVersion, setConnectionVersion] = useState({ connection: session, version: 0 });
  if (connectionVersion.connection !== session)
    setConnectionVersion({ connection: session, version: connectionVersion.version + 1 });
  const readAllowed = useAtomValue(memory.syncStatus.permissionAtom(environmentId));
  const adminAllowed = useAtomValue(memory.hubSettingsGet.permissionAtom(environmentId));
  const writeAllowed = useAtomValue(memory.upsert.permissionAtom(environmentId));
  const isGoat2Host =
    Option.isSome(session) && session.value.target?._tag === "Goat2PenConnectionTarget";
  const [wasGoat2Host, setWasGoat2Host] = useState(isGoat2Host);
  if (isGoat2Host && !wasGoat2Host) setWasGoat2Host(true);
  const supported = config !== null && supportsMemoryProtocol(config.environment.capabilities);
  // Retain the GOAT 2 undo across disconnects; the snapshot's device id fences a different host.
  if (Option.isNone(session)) {
    if (wasGoat2Host) return <Goat2MemoryEnvironment environmentId={environmentId} connected={false} />;
    return (
      <OfflineMemoryConnectionHelp environmentId={environmentId} />
    );
  }
  if (isGoat2Host) return <Goat2MemoryEnvironment environmentId={environmentId} connected />;
  if (!supported)
    return (
      <MemoryConnectionHelp
        environmentId={environmentId}
        message={gt("Update this environment's server and reconnect to use Memory.")}
      />
    );
  if (!readAllowed && !adminAllowed && !writeAllowed)
    return (
      <ScreenScrollView>
        <Copy>{gt("This connection does not have permission to manage memory.")}</Copy>
      </ScreenScrollView>
    );
  return (
    <MemoryConnected
      key={`${connectionVersion.version}:${readAllowed}:${adminAllowed}:${writeAllowed}`}
      params={params}
      readAllowed={readAllowed}
    />
  );
}

function OfflineMemoryConnectionHelp({ environmentId }: { readonly environmentId: EnvironmentId }) {
  const gt = useSafeGT();
  const { queued } = useSyncExternalStore(subscribeMemoryUndo, memoryUndoSnapshot, memoryUndoSnapshot);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState(false);
  const cancel = async () => {
    if (!claimMemoryUndo()) return;
    setBusy(true);
    setError(false);
    try { await clearQueuedMemoryUndo(); }
    catch { setError(true); }
    setBusy(false);
    releaseMemoryUndo();
  };
  return (
    <MemoryConnectionHelp
      environmentId={environmentId}
      header={
        queued?.environmentId === environmentId ? (
          <View className="gap-1 rounded-2xl border border-border bg-grouped-card px-4 py-3" accessibilityLiveRegion="polite">
            <View className="flex-row items-center justify-between gap-2">
              <Text textRole="footnote" className="flex-1 text-foreground">{gt("Will restore {name} when reconnected", { name: queued.path.split("/").at(-1) ?? queued.path })}</Text>
              <Pressable accessibilityRole="button" disabled={busy} onPress={() => { void cancel(); }} className="min-h-11 justify-center">
                <Text textRole="footnote" className="font-goat-medium text-foreground">{gt("Cancel")}</Text>
              </Pressable>
            </View>
            {error ? <Text textRole="footnote" className="text-foreground">{gt("Could not cancel the restore. Please try again.")}</Text> : null}
          </View>
        ) : null
      }
      message={gt("Reconnect this environment to manage its memory.")}
    />
  );
}

function memoryErrorMessage(error: unknown, fallback: string): string {
  return formatSettingsError(error, fallback);
}

function Goat2MemoryEnvironment({ environmentId, connected }: { readonly environmentId: EnvironmentId; readonly connected: boolean }) {
  const gt = useSafeGT();
  const rpcSession = useAtomValue(environmentSession.transportSessionValueAtom(environmentId));
  const { savedConnectionsById } = useSavedRemoteConnections();
  const config = useAtomValue(serverEnvironment.configValueAtom(environmentId));
  const deviceLabel =
    savedConnectionsById[environmentId]?.environmentLabel ??
    config?.environment.label ??
    gt("your computer");
  const rpc = Option.getOrNull(rpcSession);
  const client = connected && rpc ? (rpc.client as unknown as Goat2MemoryClient) : null;
  const [retryVersion, setRetryVersion] = useState(0);
  const [state, setState] = useState<{
    readonly snapshot: MemoryV2Snapshot | null;
    readonly client: Goat2MemoryClient | null;
    readonly generation: number;
    readonly loading: boolean;
    readonly error: string | null;
  }>({ snapshot: null, client: null, generation: 0, loading: true, error: null });
  const snapshotRef = useRef<MemoryV2Snapshot | null>(null);
  useLayoutEffect(() => {
    snapshotRef.current = state.snapshot;
  }, [state.snapshot]);

  // oxlint-disable-next-line goat/react-effect-budget -- Own the live memory subscription and abort it on retry, reconnect, or unmount.
  const loadErrorFallback = gt("Memory could not be loaded.");
  useEffect(() => {
    if (!client) {
      setState((current) => ({ ...current, loading: true, error: null }));
      return;
    }
    let active = true;
    const abort = new AbortController();
    setState((current) => ({ ...current, loading: true, error: null }));
    const subscription = watchGoat2MemorySnapshots(client, deviceLabel).pipe(
      Stream.runForEach((snapshot) => Effect.sync(() => {
        if (active) setState((current) => ({ snapshot, client, generation: current.generation + (current.client === client ? 0 : 1), loading: false, error: null }));
      })),
    );
    void Effect.runPromise(subscription, { signal: abort.signal }).catch((error: unknown) => {
      if (!active || abort.signal.aborted) return;
      setState((current) => ({
        ...current,
        loading: false,
        error: memoryErrorMessage(error, loadErrorFallback),
      }));
    });
    return () => {
      active = false;
      abort.abort();
    };
  }, [client, deviceLabel, loadErrorFallback, retryVersion]);

  const online = Boolean(client) && state.client === client && !state.loading && !state.error;
  const memorySettings = useGoat2MemorySettings({ client, online, deviceLabel, retryVersion });
  const liveSettings = memorySettings.settings;
  const actions: MemoryV2Actions = {
    ...memorySettings.actions,
    onSearch: client
      ? (query) => Effect.runPromise(client[GOAT2_MEMORY_METHODS.search]({ query }))
      : undefined,
    onRemoveFile: client
      ? (path) => removeGoat2MemoryWithUndo(client, path)
      : undefined,
    onUndoRemove: client
      ? (path, content) => undoGoat2MemoryRemove(client, path, content)
      : undefined,
    onPermanentForgetFile: client
      ? async (path) => {
          await Effect.runPromise(client[GOAT2_MEMORY_METHODS.forget]({ path }));
        }
      : undefined,
    onResetBotMemory: client
      ? async (botId) => {
          await Effect.runPromise(client[GOAT2_MEMORY_METHODS.resetBotMemory]({ botId }));
          setRetryVersion((version) => version + 1);
        }
      : undefined,
    onLoadFileHistory: client
      ? async (path) => {
          const file = snapshotRef.current?.files.find((entry) => entry.path === path);
          if (!file) throw new Error(gt("Memory file not found: {path}", { path }));
          const document = await Effect.runPromise(client[GOAT2_MEMORY_METHODS.readFile]({ path, includeHistory: true }));
          return withGoat2MemoryHistory(file, document);
        }
      : undefined,
  };

  if (state.error && !state.snapshot) {
    return (
      <ScreenScrollView contentInsetAdjustmentBehavior="automatic">
        <View className="gap-3 px-4 py-4">
          <Text textRole="title" className="font-goat-semibold text-foreground">
            {gt("Memory could not be loaded from {device}", { device: deviceLabel })}
          </Text>
          <Text textRole="body" className="text-foreground-muted">{state.error}</Text>
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={gt("Try again")}
            className="min-h-11 items-center justify-center rounded-2xl border border-border bg-grouped-card px-4"
            onPress={() => setRetryVersion((version) => version + 1)}
          >
            <Text textRole="body" className="font-goat-medium text-foreground">{gt("Try again")}</Text>
          </Pressable>
        </View>
      </ScreenScrollView>
    );
  }
  if (!state.snapshot) {
    return (
      <ScreenScrollView contentInsetAdjustmentBehavior="automatic">
        <View className="gap-3 px-4 py-4" accessibilityState={{ busy: true }}>
          <View className="gap-2.5 rounded-2xl bg-grouped-card p-4">
            <View className="h-3.5 w-2/5 rounded-full bg-subtle" />
            <View className="h-3 w-3/4 rounded-full bg-subtle" />
            <Text textRole="footnote" className="pt-1 text-foreground-muted">
              {client
                ? gt("Loading memory from {device}…", { device: deviceLabel })
                : gt("Connecting to {device}…", { device: deviceLabel })}
            </Text>
          </View>
        </View>
      </ScreenScrollView>
    );
  }
  const statusBanner = !connected || !client || state.loading || state.error ? (
    <View className="gap-2 px-4 py-3">
      <Text textRole="footnote" className="text-foreground-muted">{state.error ?? (!connected ? gt("Reconnect this environment to manage its memory.") : gt("Connecting to {device}…", { device: deviceLabel }))}</Text>
      {state.error ? (
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={gt("Try again")}
          className="min-h-11 self-start items-center justify-center rounded-xl border border-border bg-grouped-card px-4 py-2 active:opacity-80"
          onPress={() => setRetryVersion((version) => version + 1)}
        >
          <Text textRole="footnote" className="font-goat-medium text-foreground">
            {gt("Try again")}
          </Text>
        </Pressable>
      ) : null}
    </View>
  ) : null;
  return (
    <MemoryV2Screen
      key={state.snapshot.deviceId || `connection-${state.generation}`}
      environmentId={environmentId}
      snapshot={liveSettings ? {
        ...state.snapshot,
        // The switches show what the host's settings feed says now, including a change made on another device.
        memoryEnabled: liveSettings.memoryEnabled,
        episodicRetention: liveSettings.episodicRetention,
        dreamEnabled: liveSettings.dreamEnabled,
        dreamRequireL1Approval: liveSettings.dreamRequireL1Approval,
      } : state.snapshot}
      actions={actions}
      online={online}
      dreamConsent={memorySettings.dreamConsent}
      settingsAccess={memorySettings.access}
      topBanner={statusBanner}
    />
  );
}

function MemoryConnectionHelp({
  environmentId,
  header,
  message,
}: {
  readonly environmentId: EnvironmentId;
  readonly header?: ReactNode;
  readonly message: string;
}) {
  const gt = useSafeGT();
  const navigation = useNavigation();
  return (
    <ScreenScrollView>
      {header}
      <Copy>{message}</Copy>
      <SettingsRow
        icon="desktopcomputer"
        label={gt("Open environment connection")}
        onPress={() => navigation.navigate("SettingsEnvironmentDetail", { environmentId })}
      />
      <SettingsRow
        icon="desktopcomputer"
        label={gt("Saved environments")}
        target="SettingsEnvironments"
      />
    </ScreenScrollView>
  );
}

function MemoryConnected({
  params,
  readAllowed,
}: {
  readonly params: MemoryScreenParams & { environmentId: EnvironmentId };
  readonly readAllowed: boolean;
}) {
  const gt = useSafeGT();
  const registry = useContext(RegistryContext);
  const { environmentId } = params;
  const sync = useAtomCommand(memory.syncStatus);
  const [status, setStatus] = useState<MemorySyncStatus | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [savedSpace, setSavedSpace] = useState<MemorySpaceId | null>(null);
  const generation = useRef(0);
  const mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);
  const syncErrorFallback = gt("The request could not be completed.");
  const load = useCallback(async () => {
    if (!mounted.current || !registry.get(memory.syncStatus.permissionAtom(environmentId))) return;
    const before = ++generation.current;
    setError(null);
    const result = await sync({ environmentId, input: {} });
    if (
      !mounted.current ||
      before !== generation.current ||
      !registry.get(memory.syncStatus.permissionAtom(environmentId))
    )
      return;
    if (AsyncResult.isSuccess(result)) {
      setStatus(result.value);

      setError(null);
    } else if (AsyncResult.isFailure(result)) setError(failureMessageWithFallback(result, syncErrorFallback));
  }, [registry, environmentId, sync, syncErrorFallback]);
  useFocusEffect(
    useCallback(() => {
      if (readAllowed) void load();
      const subscription = AppState.addEventListener("change", (state) => {
        if (state === "active" && readAllowed) void load();
      });
      return () => {
        generation.current += 1;
        subscription.remove();
      };
    }, [load, readAllowed]),
  );
  // Turning memory off or a new effective memory model clears a pause, so status is read again.
  const config = useAtomValue(serverEnvironment.configValueAtom(environmentId));
  const memoryModel = config
    ? JSON.stringify([
        config.settings.memoryEnabled,
        configuredMemoryModelSelection(config.settings),
      ])
    : null;
  const seenModel = useRef(memoryModel);
  useEffect(() => {
    // The first value was already loaded on focus; only a change needs another read.
    // Without read access the focus effect loads once access arrives.
    if (seenModel.current === memoryModel || !readAllowed) return;
    const timer = setTimeout(() => {
      seenModel.current = memoryModel;
      void load();
    }, 0);
    return () => clearTimeout(timer);
  }, [memoryModel, load, readAllowed]);
  const generationHold = status?.generationHold;
  useEffect(() => {
    const delay = memoryHoldRefreshDelayMs(generationHold, Date.now());
    if (delay === null) return;
    const timer = setTimeout(() => void load(), delay);
    return () => clearTimeout(timer);
  }, [generationHold, load]);
  const readySpace = memoryLocalSpace(status);
  if (readySpace && readySpace !== savedSpace) setSavedSpace(readySpace);
  const space = params.memorySpaceId ?? readySpace ?? savedSpace;
  const enabled =
    status !== null && status.state !== "disabled" && status.state !== "bootstrapping";
  return (
    <NativeHeaderTopInset enabled={Boolean(error)} className="flex-1">
      {status?.state === "bootstrapping" && status.memorySpaceId ? (
        <MemoryBootstrapRefresh
          environmentId={environmentId}
          memorySpaceId={status.memorySpaceId}
          onChange={load}
        />
      ) : null}
      {error ? <Copy>{gt("Could not load memory status.")}</Copy> : null}
      {space && readAllowed ? (
        <MemoryBrowser
          key={space}
          params={params}
          memorySpaceId={space}
          memoryEnabled={enabled}
          onSyncRefresh={load}
          status={status}
        />
      ) : (
        <ScreenScrollView contentInsetAdjustmentBehavior={error ? "never" : "automatic"}>
          <MemoryConversationSettings environmentId={environmentId} />
          {status ? <MemoryStatusRows status={status} /> : null}
          <MemorySyncDiagnostics environmentId={environmentId} status={status} onRefresh={load} />
          <MemoryAdministration
            environmentId={environmentId}
            onSharingRefresh={() => void load()}
            sync={status}
          />
          <SettingsSection title={gt("Memories")}>
            <Copy>
              {!readAllowed
                ? gt("Memory read permission is required to view records.")
                : status?.state === "disabled"
                  ? gt("Turn on memory to see and save memories.")
                  : gt("Memory is getting ready.")}
            </Copy>
          </SettingsSection>
          {error ? <Action label={gt("Retry memory status")} onPress={() => void load()} /> : null}
        </ScreenScrollView>
      )}
    </NativeHeaderTopInset>
  );
}

function MemoryBootstrapRefresh({
  environmentId,
  memorySpaceId,
  onChange,
}: {
  environmentId: EnvironmentId;
  memorySpaceId: MemorySpaceId;
  onChange: () => Promise<void>;
}) {
  const exposure = useAtomValue(memory.exposureAtom({ environmentId, input: { memorySpaceId } }));
  useEffect(() => {
    if (exposure.ready) void onChange();
  }, [exposure, onChange]);
  return null;
}

function MemoryBrowser({
  params,
  memorySpaceId,
  ...props
}: {
  readonly params: MemoryScreenParams & { environmentId: EnvironmentId };
  readonly memorySpaceId: MemorySpaceId;
  readonly onSyncRefresh: () => Promise<void>;
  readonly memoryEnabled: boolean;
  readonly status: MemorySyncStatus | null;
}) {
  const gt = useSafeGT();
  const projects = useProjects().filter(
    (project) => project.environmentId === params.environmentId,
  );
  const getBinding = useAtomCommand(memory.projectBindingGet);
  const canGetBinding = useAtomValue(memory.projectBindingGet.permissionAtom(params.environmentId));
  const [scope, setScope] = useState<MemoryScope | null>({ kind: "user" });
  const [selection, setSelection] = useState("user");
  const [browsing, setBrowsing] = useState(false);
  const retireImport = useRef<() => Promise<void>>(async () => {});
  const [error, setError] = useState<string | null>(null);
  const generation = useRef(0);
  useEffect(
    () => () => {
      generation.current += 1;
    },
    [],
  );
  async function choose(project: (typeof projects)[number] | null, thread = false) {
    const attempt = ++generation.current;
    try {
      await retireImport.current();
    } catch {
      if (generation.current === attempt)
        setError(gt("Could not clear the previous import. Reopen Settings before changing projects."));
      return;
    }
    if (generation.current !== attempt) return;
    setBrowsing(true);
    setSelection(thread ? "thread" : project ? `project:${project.id}` : "user");
    setError(null);
    const projectRef = project
      ? { environmentId: params.environmentId, projectId: project.id }
      : thread
        ? params.project
        : undefined;
    setScope(
      projectRef
        ? null
        : thread
          ? (memoryScopeForSelection("thread", params, null) ?? null)
          : { kind: "user" },
    );
    if (!projectRef) return;
    const result = await getBinding({
      environmentId: params.environmentId,
      input: {
        memorySpaceId,
        project: projectRef,
      },
    });
    if (generation.current !== attempt) return;
    if (!AsyncResult.isSuccess(result)) {
      setError(gt("Could not load project memory scope. Choose the project again to retry."));
      return;
    }
    const next = thread
      ? memoryScopeForSelection("thread", params, result.value.projectKey)
      : memoryProjectScope(result.value, project?.repositoryIdentity);
    setScope(next ?? null);
    if (!next) setError(gt("This project needs a repository or an explicit shared memory key."));
  }
  const selectedProjectMissing =
    selection.startsWith("project:") &&
    !projects.some((project) => `project:${project.id}` === selection);
  const scopePicker = (
    <SettingsSection title={gt("Memory scope")}>
      <Menu
        title={gt("Memory scope")}
        actions={[
          { id: "user", title: gt("User"), state: selection === "user" ? "on" : "off" },
          ...(params.thread
            ? [
                {
                  id: "thread",
                  title: gt("Thread"),
                  state: selection === "thread" ? ("on" as const) : ("off" as const),
                  attributes: { disabled: Boolean(params.project) && !canGetBinding },
                },
              ]
            : []),
          ...projects.map((project) => ({
            id: `project:${project.id}`,
            title: project.title,
            state: selection === `project:${project.id}` ? ("on" as const) : ("off" as const),
            attributes: { disabled: !canGetBinding },
          })),
        ]}
        onPressAction={({ nativeEvent }) => {
          if (nativeEvent.event === "user") void choose(null);
          else if (nativeEvent.event === "thread") void choose(null, true);
          else {
            const project = projects.find((item) => `project:${item.id}` === nativeEvent.event);
            if (project && canGetBinding) void choose(project);
          }
        }}
      >
        <SettingsRow
          icon="book"
          label={gt("Memory scope")}
          value={
            selection === "thread"
              ? gt("Thread")
              : selection === "user"
                ? gt("User")
                : projects.find((project) => `project:${project.id}` === selection)?.title
          }
        />
      </Menu>
      {!canGetBinding && projects.length > 0 ? (
        <Copy>{gt("Project scope requires memory write permission to look up its shared key.")}</Copy>
      ) : null}
      {error ? <Copy>{error}</Copy> : null}
      {selectedProjectMissing ? (
        <Copy>{gt("Selected project is no longer available. Choose another scope.")}</Copy>
      ) : !scope && !error ? (
        <Copy>{gt("Loading project memory scope")}</Copy>
      ) : null}
    </SettingsSection>
  );
  return scope && !selectedProjectMissing ? (
    <ScopedMemoryBrowser
      key={JSON.stringify(scope)}
      {...props}
      params={
        browsing
          ? {
              ...params,
              memoryId: undefined,
              resolutionId: undefined,
              project:
                selection === "thread"
                  ? params.project
                  : selection === "user"
                    ? undefined
                    : {
                        environmentId: params.environmentId,
                        projectId: ProjectId.make(selection.slice("project:".length)),
                      },
              thread: selection === "thread" ? params.thread : undefined,
            }
          : params
      }
      memorySpaceId={memorySpaceId}
      scope={scope}
      scopePicker={scopePicker}
      retireImport={retireImport}
    />
  ) : (
    <ScreenScrollView>{scopePicker}</ScreenScrollView>
  );
}

function ScopedMemoryBrowser({
  params,
  memorySpaceId,
  onSyncRefresh,
  memoryEnabled,
  status,
  scope,
  scopePicker,
  retireImport,
}: {
  readonly params: MemoryScreenParams & { environmentId: EnvironmentId };
  readonly memorySpaceId: MemorySpaceId;
  readonly onSyncRefresh: () => Promise<void>;
  readonly memoryEnabled: boolean;
  readonly status: MemorySyncStatus | null;
  readonly scope: MemoryScope;
  readonly scopePicker: React.ReactNode;
  readonly retireImport: React.RefObject<() => Promise<void>>;
}) {
  const gt = useSafeGT();
  const insets = useSafeAreaInsets();
  const dockInset = use(ScreenScrollViewBottomInset);
  const registry = useContext(RegistryContext);
  const canWrite = useAtomValue(memory.upsert.permissionAtom(params.environmentId));
  const capabilities = useAtomValue(serverEnvironment.configValueAtom(params.environmentId))
    ?.environment.capabilities.memory;
  const [origin, setOrigin] = useState<ScopedThreadRef | undefined>(params.thread);
  const [query, setQuery] = useState("");
  const [search, setSearch] = useState("");
  const [cursor, setCursor] = useState<string | undefined>();
  const [selected, setSelected] = useState(params.memoryId);
  const [creating, setCreating] = useState(false);
  const projects = useProjects().filter(
    (project) => project.environmentId === params.environmentId,
  );
  const [projectRef, setProjectRef] = useState(params.project);
  const sameProject = projectRef?.projectId === params.project?.projectId;
  const effectiveParams = useMemo(
    () => ({
      ...params,
      project: projectRef,
      thread: sameProject ? params.thread : undefined,
    }),
    [params, projectRef, sameProject],
  );
  const [binding, setBinding] = useState<MemoryProjectBinding | null>(null);
  const acceptBinding = useCallback((value: MemoryProjectBinding | null) => setBinding(value), []);
  const [scopeKind, setScopeKind] = useState<MemoryScope["kind"] | null>("user");
  const importScope = useMemo(
    () =>
      scopeKind
        ? memoryScopeForSelection(scopeKind, effectiveParams, binding?.projectKey ?? null)
        : undefined,
    [scopeKind, effectiveParams, binding],
  );
  const bindingToken = JSON.stringify([projectRef, binding?.version, binding?.projectKey]);
  const [seenProjects, setSeenProjects] = useState<ReadonlySet<string>>(
    () => new Set(projects.map((project) => project.id)),
  );
  if (projects.some((project) => !seenProjects.has(project.id)))
    setSeenProjects(new Set([...seenProjects, ...projects.map((project) => project.id)]));
  const projectExists =
    !projectRef ||
    projects.some((project) => project.id === projectRef.projectId) ||
    (!seenProjects.has(projectRef.projectId) && params.project?.projectId === projectRef.projectId);
  const [quarantine, setQuarantine] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);
  const forget = useAtomCommand(memory.forget);
  const liveDestination = useMemoryLifetime(params.environmentId);
  // This owner survives the detail's immediate forget fence.
  async function forgetMemory(input: MemoryForgetInput, imported: boolean) {
    const result = await forget({ environmentId: params.environmentId, input });
    if (
      liveDestination() &&
      readEnvironmentScope(params.environmentId, AuthMemoryReadScope) &&
      registry.get(memory.forget.permissionAtom(params.environmentId))
    ) {
      if (AsyncResult.isSuccess(result)) {
        if (result.value.outcome === "rejected") {
          setNotice(gt("Could not forget this memory. Review the record before trying again."));
        } else {
          setSelected((current) => (current === input.memoryId ? undefined : current));
          setNotice(
            gt("Forgotten. Other devices remove it when they sync.") +
              (imported ? ` ${MEMORY_FORGET_NOTICE}` : ""),
          );
          registry.refresh(atom);
        }
      } else if (AsyncResult.isFailure(result))
        setNotice(gt("Forget request failed. Try again to continue this request."));
    }
    return result;
  }
  const exposure = useAtomValue(
    memory.exposureAtom({ environmentId: params.environmentId, input: { memorySpaceId } }),
  );
  const generation = exposure.ready ? exposure.forgetGeneration : null;
  const [forgetGeneration, setForgetGeneration] = useState(generation);
  if (forgetGeneration !== generation) {
    setForgetGeneration(generation);
    // The first ready exposure establishes the fence for a direct link.
    if (forgetGeneration !== null) {
      setSelected(undefined);
      setCreating(false);
    }
  }
  const [wasEnabled, setWasEnabled] = useState(memoryEnabled);
  if (wasEnabled !== memoryEnabled) {
    setWasEnabled(memoryEnabled);
    setCreating(false);
  }
  const input = memoryBrowseInput({
    memorySpaceId,
    limit: PAGE_SIZE,
    scope,
    ...(capabilities?.originFilter && origin ? { origin } : {}),
    ...(capabilities?.scopeMoves ? { includeScopeVersion: true } : {}),
    ...(cursor ? { cursor } : {}),
  });
  const atom = search
    ? memory.search({
        environmentId: params.environmentId,
        input: memorySearchInput(input, search),
      })
    : memory.list({
        environmentId: params.environmentId,
        input: { ...input, includeQuarantined: quarantine },
      });
  const result = useAtomValue(atom);
  const page = AsyncResult.isSuccess(result) ? Option.getOrNull(result.value) : null;
  const batch = useMobileMemoryBatch(
    params.environmentId,
    capabilities?.originFilter === true || capabilities?.scopeMoves === true,
    memoryEnabled && capabilities?.scopeMoves === true,
    memorySpaceId,
    JSON.stringify([scope, search, origin, cursor, quarantine]),
    () => registry.refresh(atom),
    page?.items ?? [],
    () => {
      const current = registry.get(atom);
      return AsyncResult.isSuccess(current) ? (Option.getOrNull(current.value)?.items ?? []) : [];
    },
  );
  function openMemory(item: MemoryItem) {
    registry.refresh(
      memory.read({
        environmentId: params.environmentId,
        input: { memorySpaceId, memoryId: item.memoryId },
      }),
    );
    setSelected(item.memoryId);
  }
  if (selected)
    return (
      <MemoryDetails
        key={selected}
        params={params}
        memorySpaceId={memorySpaceId}
        memoryId={selected}
        memoryEnabled={memoryEnabled}
        onClose={() => setSelected(undefined)}
        scopeMoves={capabilities?.scopeMoves === true}
        onMoved={() => {
          setNotice(gt("Memory moved."));
          setSelected(undefined);
          registry.refresh(atom);
        }}
        onForget={forgetMemory}
      />
    );
  if (creating && memoryEnabled)
    return (
      <MemoryEditor
        environmentId={params.environmentId}
        memorySpaceId={memorySpaceId}
        scope={scope}
        scopeLabel={
          projects.find((project) => project.id === params.project?.projectId)?.title ??
          memoryScopeLabel(scope)
        }
        onSaveSettled={(status) => status === "pending" && setNotice(memorySaveMessage.pending)}
        onClose={() => {
          setCreating(false);
          registry.refresh(atom);
        }}
      />
    );
  return (
    <LegendList
      // Rows hold no state: a selection row is keyed by its memory and the batch keeps what is checked.
      recycleItems
      // A one-line memory preview with its scope line and padding.
      estimatedItemSize={64}
      // Recycled rows re-render only when their memory or this changes: selecting mode and checks.
      extraData={{ batch, openMemory }}
      renderScrollComponent={Platform.OS === "ios" ? NativeScrollView : undefined}
      data={page?.items ?? []}
      keyExtractor={(item) => item.memoryId}
      contentInsetAdjustmentBehavior="automatic"
      contentContainerStyle={
        Platform.OS === "android"
          ? { paddingBottom: Math.max(insets.bottom + 24, dockInset) }
          : undefined
      }
      ListHeaderComponent={
        <>
          <MemoryConversationSettings environmentId={params.environmentId} />
          <MemoryAdministration
            environmentId={params.environmentId}
            onSharingRefresh={() => void onSyncRefresh()}
            sync={status}
          />
          {status ? <MemoryStatusRows status={status} /> : null}
          <MemorySyncDiagnostics
            environmentId={params.environmentId}
            status={status}
            onRefresh={onSyncRefresh}
          />
          {scopePicker}
          <SettingsSection title={gt("Import scope")}>
            <Copy>{gt("Select a scope for imports. Existing memories keep their scope.")}</Copy>
            {(["user", "project", "thread"] as const).map((kind) => (
              <SettingsSwitchRow
                key={kind}
                label={
                  kind === "user"
                    ? gt("Scope: user")
                    : kind === "project"
                      ? gt("Scope: project")
                      : gt("Scope: thread")
                }
                value={scopeKind === kind}
                disabled={
                  kind === "project"
                    ? !binding?.projectKey || !projectExists
                    : kind === "thread"
                      ? !effectiveParams.thread
                      : false
                }
                onValueChange={(value) => {
                  setScopeKind(value ? kind : null);
                  setCursor(undefined);
                }}
              />
            ))}
            {projectRef ? (
              <Copy>
                {projects.find((project) => project.id === projectRef.projectId)?.title ??
                  gt("Selected project")}
              </Copy>
            ) : (
              <Copy>
                {gt("No project selected. User scope is available; select a project for project scope.")}
              </Copy>
            )}
            <MemoryProjectPicker
              environmentId={params.environmentId}
              label={gt("Choose project…")}
              candidateLabel={gt("Select project: ")}
              onSelect={(projectId) => {
                void (async () => {
                  await retireImport.current();
                  setBinding(null);
                  setScopeKind(null);
                  setProjectRef({ environmentId: params.environmentId, projectId });
                })().catch(() =>
                  setNotice(
                    gt("Could not clear the previous import. Reopen Settings before changing projects."),
                  ),
                );
              }}
            />
            {projectRef ? (
              <Action
                label={gt("Clear selected project")}
                onPress={() => {
                  void (async () => {
                    await retireImport.current();
                    setProjectRef(undefined);
                    setBinding(null);
                    setScopeKind(null);
                  })().catch(() =>
                    setNotice(
                      gt("Could not clear the previous import. Reopen Settings before changing projects."),
                    ),
                  );
                }}
              />
            ) : null}
          </SettingsSection>
          {projectRef && projectExists ? (
            <MemoryProjectSettings
              key={JSON.stringify(projectRef)}
              environmentId={params.environmentId}
              memorySpaceId={memorySpaceId}
              project={projectRef}
              onBinding={acceptBinding}
              beforeChange={() => retireImport.current()}
            />
          ) : null}
          {!projectRef || binding ? (
            <MemoryImportSettings
              params={effectiveParams}
              memorySpaceId={memorySpaceId}
              scope={importScope}
              bindingToken={bindingToken}
              enabled={memoryEnabled && projectExists}
              retireRef={retireImport}
            />
          ) : null}
          {capabilities?.saveSuggestions ? (
            <MobileMemorySuggestions
              environmentId={params.environmentId}
              memorySpaceId={memorySpaceId}
              onSaved={() => registry.refresh(atom)}
            />
          ) : null}
          <SettingsSection title={gt("Memories")}>
            {!memoryEnabled ? (
              <Copy>{gt("Saved memories stay. Turn on memory to save new memories.")}</Copy>
            ) : null}
            {notice ? <Copy>{notice}</Copy> : null}
            {page && page.items.length > 0 && presentMemoryPage(page, Boolean(search)) ? (
              <Copy>{presentMemoryPage(page, Boolean(search))}</Copy>
            ) : null}
          </SettingsSection>
          {capabilities?.originFilter ? (
            <MobileMemoryOriginPicker
              environmentId={params.environmentId}
              {...(origin ? { origin } : {})}
              {...(params.thread ? { fromLink: params.thread } : {})}
              onChange={(value) => {
                setOrigin(value);
                setCursor(undefined);
              }}
            />
          ) : null}
          {batch.controls}
          <Field label={gt("Search memory")} value={query} onChange={setQuery} />
          <Action
            label={gt("Search")}
            onPress={() => {
              setSearch(query.trim());
              setCursor(undefined);
            }}
          />
          {query || search ? (
            <Action
              label={gt("Clear")}
              onPress={() => {
                setQuery("");
                setSearch("");
                setCursor(undefined);
              }}
            />
          ) : null}
          <SettingsSwitchRow
            label={gt("Include quarantined")}
            subtitle={search ? gt("Quarantined memories are excluded from search.") : undefined}
            value={search ? false : quarantine}
            disabled={Boolean(search)}
            onValueChange={(value) => {
              setQuarantine(value);
              setCursor(undefined);
            }}
          />
          <Action
            label={gt("Remember something")}
            onPress={() => setCreating(true)}
            disabled={!canWrite || !memoryEnabled || !scope}
          />
        </>
      }
      renderItem={({ item }) =>
        batch.selecting ? (
          batch.row(item)
        ) : (
          <MemoryListRow item={item} onPress={openMemory} />
        )
      }
      ListEmptyComponent={
        <Copy>
          {AsyncResult.isFailure(result)
            ? gt("Could not load memory. Refresh to try again.")
            : page
              ? presentMemoryPage(page, Boolean(search))
              : gt("Waiting for memory access or fresh data. Refresh to try again.")}
        </Copy>
      }
      ListFooterComponent={
        <>
          {batch.hiddenRows}
          {!page || AsyncResult.isFailure(result) ? (
            <Action label={gt("Refresh memories")} onPress={() => registry.refresh(atom)} />
          ) : null}
          {page?.nextCursor ? (
            <Action
              label={gt("Next page")}
              disabled={!page?.nextCursor}
              onPress={() => setCursor(page?.nextCursor ?? undefined)}
            />
          ) : null}
          {cursor ? <Action label={gt("First page")} onPress={() => setCursor(undefined)} /> : null}
        </>
      }
    />
  );
}

function originalDisplay(history: MemoryHistoryPage, id: MemoryRevisionId) {
  const index = history.revisions.findIndex((pair) => pair.revision.revisionId === id);
  const pair = history.revisions[index];
  return { number: index + 1, pair };
}

function MemoryDetails({
  params,
  memorySpaceId,
  memoryId,
  memoryEnabled,
  scopeMoves,
  onMoved,
  onForget,
  onClose,
}: {
  readonly params: MemoryScreenParams & { environmentId: EnvironmentId };
  readonly memorySpaceId: MemorySpaceId;
  readonly memoryId: MemoryId;
  readonly memoryEnabled: boolean;
  readonly scopeMoves: boolean;
  readonly onMoved: () => void;
  readonly onForget: (
    input: MemoryForgetInput,
    imported: boolean,
  ) => Promise<AsyncResult.AsyncResult<import("@goat2/contracts").MemoryMutationReceipt, unknown>>;
  readonly onClose: () => void;
}) {
  const gt = useSafeGT();
  const formattingLocale = useFormattingLocale();
  const registry = useContext(RegistryContext);
  const { savedConnectionsById } = useSavedRemoteConnections();
  const deviceName = (id: EnvironmentId) =>
    savedConnectionsById[id]?.environmentLabel ?? gt("Unknown device");
  const target = { environmentId: params.environmentId, input: { memorySpaceId, memoryId } };
  const readAtom = memory.read({
    ...target,
    input: { ...target.input, ...(scopeMoves ? { includeScopeVersion: true } : {}) },
  });
  const result = useAtomValue(readAtom);
  const item = AsyncResult.isSuccess(result) ? Option.getOrNull(result.value) : null;
  const moveAllowed = useAtomValue(memory.move.permissionAtom(params.environmentId));
  const canMove = memoryEnabled && scopeMoves && moveAllowed;
  const move = canMove && item ? memoryMoveCandidate(item) : null;
  const [cursor, setCursor] = useState<string | undefined>();
  const historyAtom = memory.history({
    ...target,
    input: { ...target.input, limit: PAGE_SIZE, ...(cursor ? { cursor } : {}) },
  });
  const historyResult = useAtomValue(historyAtom);
  const history = AsyncResult.isSuccess(historyResult)
    ? Option.getOrNull(historyResult.value)
    : null;
  const [source, setSource] = useState<MemoryReadSourceInput | null>(null);
  const canWrite = useAtomValue(memory.upsert.permissionAtom(params.environmentId));
  const canForget = useAtomValue(memory.forget.permissionAtom(params.environmentId));
  const session = useMemoryEditSession({
    environmentId: params.environmentId,
    memorySpaceId,
    memoryId,
    item,
    canWrite: canWrite && memoryEnabled,
    refresh: () => registry.refresh(readAtom),
  });
  // Shown where the body was once one has been seen and its gap is known, or this view asked again.
  const gapNotice =
    session.seenBody && (session.gap !== null || session.ownRequest !== null)
      ? memoryBodyGapNotice(session)
      : null;
  const canReadOriginal = useEnvironmentScope(params.environmentId, AuthOrchestrationReadScope);
  const liveDestination = useMemoryLifetime(params.environmentId);
  const [confirmForget, setConfirmForget] = useState(false);
  const intent = useRef<{
    operationId: MemoryOperationId;
    expectedHeads: ReturnType<typeof memoryExpectedHeads>;
  } | null>(null);
  const busy = useRef(false);
  const [pending, setPending] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);
  const [retry, setRetry] = useState(false);
  const mounted = useRef(true);
  useEffect(
    () => () => {
      mounted.current = false;
    },
    [],
  );
  const [hadItem, setHadItem] = useState(item !== null);
  if (hadItem !== (item !== null)) {
    setHadItem(item !== null);
    if (!item) {
      setSource(null);
      setConfirmForget(false);
    }
  }
  async function performForget() {
    const current = registry.get(readAtom);
    const live = AsyncResult.isSuccess(current) ? Option.getOrNull(current.value) : null;
    if (
      !liveDestination() ||
      !readEnvironmentScope(params.environmentId, AuthMemoryReadScope) ||
      busy.current ||
      !registry.get(memory.forget.permissionAtom(params.environmentId))
    )
      return;
    if (!intent.current) {
      if (!live) return;
      intent.current = { operationId: operationId(), expectedHeads: memoryExpectedHeads(live) };
    }
    const activeIntent = intent.current;
    if (!activeIntent) return;
    busy.current = true;
    setPending(true);
    await runWithFinally(
      async () => {
        const result = await onForget(
          { memorySpaceId, memoryId, ...activeIntent },
          live?.status === "active" && live.payload.evidence.some((e) => e.origin === "import"),
        );
        if (!mounted.current || !registry.get(memory.forget.permissionAtom(params.environmentId)))
          return;
        if (AsyncResult.isSuccess(result)) {
          if (result.value.outcome === "rejected") {
            intent.current = null;
            setRetry(false);
            setNotice(gt("Could not forget this memory. Review the record before trying again."));
            return;
          }
          intent.current = null;
          setRetry(false);
          registry.refresh(readAtom);
          registry.refresh(historyAtom);
        } else if (AsyncResult.isFailure(result)) {
          setRetry(true);
          setNotice(gt("{message} Retry uses the same request.", { message: failureMessage(result, gt) }));
        }
      },
      () => {
        busy.current = false;
        if (mounted.current) setPending(false);
      },
    );
  }
  const editing = Boolean(session.start && memoryEnabled);
  const hasNativeHeader = useMemorySubHeader(
    editing
      ? null
      : {
          title: gt("Memory details"),
          backLabel: gt("Close details"),
          onBack: onClose,
        },
  );
  useHardwareBack(!editing, () => {
    onClose();
    return true;
  });
  if (session.start && memoryEnabled)
    return (
      <MemoryEditor
        environmentId={params.environmentId}
        memorySpaceId={memorySpaceId}
        scope={session.start.scope}
        start={session.start}
        seedText={item?.status === "active" ? item.payload.text : undefined}
        {...session.editor}
        onReviewLatest={session.reviewLatest}
        onClose={() => {
          session.close();
          registry.refresh(readAtom);
        }}
      />
    );
  const detailsBody = (
    <ScreenScrollView contentInsetAdjustmentBehavior="automatic">
      {notice ? <Copy>{notice}</Copy> : null}
      {session.notice ? <Copy>{session.notice}</Copy> : null}
      <MemoryEditRecovery session={session} item={item} canWrite={canWrite && memoryEnabled} />
      {item ? (
        <>
          <Copy>
            {presentMemoryItem(item).label}
            {presentMemoryItem(item).syncLabel ? ` · ${presentMemoryItem(item).syncLabel}` : ""}
            {presentMemoryItem(item).cleanupLabel
              ? ` · ${presentMemoryItem(item).cleanupLabel}`
              : ""}
          </Copy>
          <MemoryProvenanceBadge item={item} />
          {item.status === "active" ? (
            <>
              <Copy>{item.payload.text}</Copy>
              <Copy>
                {gt("Source: {provider} · {device}", {
                  provider: item.revision.provenance.provider ?? gt("User"),
                  device: deviceName(item.revision.provenance.environmentId),
                })}
              </Copy>
              <Action
                label={gt("Edit")}
                disabled={!canWrite || !memoryEnabled || pending || session.needsReview}
                onPress={() => session.begin(item)}
              />
              {item.payload.evidence.map((evidence) =>
                evidence.sourceThread && evidence.messageIds.length > 0 ? (
                  <Action
                    key={JSON.stringify(evidence)}
                    label={gt("Read original on {device}", {
                      device: deviceName(evidence.sourceThread.environmentId),
                    })}
                    disabled={!canReadOriginal}
                    onPress={() =>
                      setSource({
                        memorySpaceId,
                        memoryId,
                        sourceThread: evidence.sourceThread!,
                        messageIds: evidence.messageIds,
                        limit: PAGE_SIZE,
                      })
                    }
                  />
                ) : null,
              )}
            </>
          ) : null}
        </>
      ) : (
        <>
          {AsyncResult.isFailure(result) || !gapNotice ? (
            <Copy>
              {AsyncResult.isFailure(result)
                ? gt("Could not load this memory.")
                : gt("Memory unavailable or awaiting fresh access.")}
            </Copy>
          ) : gapNotice.line ? (
            <Copy>{gapNotice.line}</Copy>
          ) : null}
          {gapNotice?.showAgain ? <Action label={gt("Show again")} onPress={session.showAgain} /> : null}
          {canMove && session.gap === "unchanged" ? (
            <Copy>{gt("Show the memory again to move it.")}</Copy>
          ) : null}
        </>
      )}
      {canMove ? (
        <MobileMemoryMoveControl
          environmentId={params.environmentId}
          memorySpaceId={memorySpaceId}
          candidates={move ? [move] : []}
          isCurrent={(candidate) => {
            const current = registry.get(readAtom);
            const live = AsyncResult.isSuccess(current) ? Option.getOrNull(current.value) : null;
            return live !== null && memoryMoveCandidateCurrent(candidate, [live]);
          }}
          onMoved={(allMoved) => {
            if (allMoved) onMoved();
            else {
              registry.refresh(readAtom);
              registry.refresh(historyAtom);
            }
          }}
        />
      ) : null}
      {item && !retry ? (
        <Action
          label={gt("Forget")}
          disabled={!canForget || !presentMemoryItem(item).canForget || pending}
          onPress={() => setConfirmForget(true)}
        />
      ) : null}
      {pending ? <Copy>{gt("Forget request pending.")}</Copy> : null}
      {retry ? (
        <Action
          label={gt("Retry forget request")}
          disabled={!canForget || pending}
          onPress={() => void performForget()}
        />
      ) : null}
      {confirmForget ? (
        <MemoryConfirmation
          title={gt("Forget this memory?")}
          message={
            gt("Forget this memory and its derived content?") +
            (item?.status === "active" && item.payload.evidence.some((e) => e.origin === "import")
              ? ` ${MEMORY_FORGET_NOTICE}`
              : "")
          }
          label={gt("Confirm forget")}
          onClose={() => setConfirmForget(false)}
          onConfirm={() => {
            setConfirmForget(false);
            void performForget();
          }}
        />
      ) : null}
      <Action
        label={gt("Refresh details")}
        onPress={() => {
          registry.refresh(readAtom);
          registry.refresh(historyAtom);
        }}
      />
      {source && item ? (
        <MemorySource
          key={JSON.stringify(source)}
          environmentId={params.environmentId}
          input={source}
          onClose={() => setSource(null)}
        />
      ) : null}
      <SettingsSection title={gt("History")}>
        {item ? (
          <>
            {history?.revisions.map((pair) => {
              const num = originalDisplay(history, pair.revision.revisionId).number;
              const time = formatMemoryTime(pair.revision.createdAtUtc, gt, formattingLocale);
              const provider = pair.revision.provenance.provider ?? gt("User");
              const isOriginal = history.resolutions.some((r) =>
                r.resolution.inputRevisionIds.includes(pair.revision.revisionId),
              );
              return (
                <View key={pair.revision.revisionId}>
                  <Copy>
                    {isOriginal
                      ? gt("Original {number} · {time} · {provider}", { number: num, time, provider })
                      : gt("Version {number} · {time} · {provider}", { number: num, time, provider })}
                  </Copy>
                  <Copy>{pair.payload?.text ?? gt("Original unavailable")}</Copy>
                </View>
              );
            })}
            {history?.resolutions.map((entry) => {
              const view = presentMemoryResolution(entry);
              const summary = `${view.label} · ${view.providerLabel} · ${view.effectiveModel} · ${deviceName(view.resolvingEnvironmentId)}`;
              return (
                <View key={entry.resolution.resolutionId}>
                  <Copy>
                    {params.resolutionId === entry.resolution.resolutionId
                      ? gt("Selected resolution · {summary}", { summary })
                      : summary}
                  </Copy>
                  <Copy>
                    {gt("Applied: {appliedAt} · Revert deadline: {deadline}", {
                      appliedAt: formatMemoryTime(view.appliedAtUtc, gt, formattingLocale),
                      deadline: formatMemoryTime(view.revertDeadlineUtc, gt, formattingLocale),
                    })}
                  </Copy>
                  <Copy>{entry.payload?.judgment ?? gt("Judgment unavailable")}</Copy>
                  {item?.status === "active" &&
                  history &&
                  memoryEnabled &&
                  item.revision.revisionId === entry.resolution.resultRevisionId &&
                  entry.resolution.revertsResolutionId === undefined ? (
                    <MemoryRevertControl
                      environmentId={params.environmentId}
                      item={item}
                      entry={entry}
                      history={history}
                      readCurrent={() => {
                        const value = registry.get(readAtom);
                        return AsyncResult.isSuccess(value) ? Option.getOrNull(value.value) : null;
                      }}
                      readHistory={() => {
                        const value = registry.get(historyAtom);
                        return AsyncResult.isSuccess(value) ? Option.getOrNull(value.value) : null;
                      }}
                      onSettled={() => {
                        registry.refresh(readAtom);
                        registry.refresh(historyAtom);
                      }}
                    />
                  ) : null}
                </View>
              );
            })}
          </>
        ) : null}
        {history?.revertResults.map((value) => (
          <Copy key={value.operationId}>{presentMemoryRevertResult(value).label}</Copy>
        ))}
        {history?.reports.map((report) => (
          <MemoryReport key={report.reportId} report={report} />
        ))}
        {history ? (
          <MemoryReportRetry
            reports={history.reports}
            environmentId={params.environmentId}
            memorySpaceId={memorySpaceId}
            memoryId={memoryId}
          />
        ) : null}
        <Copy>{gt("History is live. Return to the first page to see new changes.")}</Copy>
        <Action
          label={gt("Next history page")}
          disabled={!history?.nextCursor}
          onPress={() => setCursor(history?.nextCursor ?? undefined)}
        />
        <Action
          label={gt("First history page")}
          disabled={!cursor}
          onPress={() => setCursor(undefined)}
        />
      </SettingsSection>
    </ScreenScrollView>
  );
  if (hasNativeHeader) return detailsBody;
  return (
    <View className="flex-1 bg-sheet">
      <SheetHeader
        presentation="inline"
        title={gt("Memory details")}
        onClose={onClose}
        accessibilityLabel={gt("Close details")}
        showBottomBorder
      />
      {detailsBody}
    </View>
  );
}

function MemoryRevertControl({
  environmentId,
  item,
  entry,
  history,
  readCurrent,
  readHistory,
  onSettled,
}: {
  environmentId: EnvironmentId;
  item: MemoryItem;
  entry: MemoryHistoryPage["resolutions"][number];
  history: MemoryHistoryPage;
  readCurrent: () => MemoryItem | null;
  readHistory: () => MemoryHistoryPage | null;
  onSettled: () => void;
}) {
  const gt = useSafeGT();
  const formattingLocale = useFormattingLocale();
  const registry = useContext(RegistryContext);
  const liveDestination = useMemoryLifetime(environmentId);
  const allowed = useAtomValue(memory.revertResolution.permissionAtom(environmentId));
  const revert = useAtomCommand(memory.revertResolution);
  const { savedConnectionsById } = useSavedRemoteConnections();
  const config = useAtomValue(serverEnvironment.configValueAtom(environmentId));
  const supportsInputs = config?.environment.capabilities.memory?.resolutionInputs === true;
  const [originalCursor, setOriginalCursor] = useState<string | undefined>();
  const originalsAtom = memory.history({
    environmentId,
    input: {
      memorySpaceId: item.memorySpaceId,
      memoryId: item.memoryId,
      ...(supportsInputs ? { resolutionInputsFor: entry.resolution.resolutionId } : {}),
      limit: 20,
      ...(originalCursor ? { cursor: originalCursor } : {}),
    },
  });
  const originalsResult = useAtomValue(originalsAtom);
  const originalPage = AsyncResult.isSuccess(originalsResult)
    ? Option.getOrNull(originalsResult.value)
    : null;
  const revertHistory = supportsInputs
    ? {
        ...history,
        revisions: originalPage?.revisions ?? [],
        restorableRevisionIds: originalPage?.restorableRevisionIds ?? [],
      }
    : history;
  const previousHistory = useRef(history);
  useEffect(() => {
    if (previousHistory.current !== history) registry.refresh(originalsAtom);
    previousHistory.current = history;
  }, [history, registry, originalsAtom]);
  const [selected, setSelected] = useState<MemoryRevisionId | null>(null);
  const [intent, setIntent] = useState<MemoryRevertResolutionInput | null>(null);
  const [result, setResult] = useState<MemoryRevertResult | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [pending, setPending] = useState(false);
  const busy = useRef(false);
  const [openedAt] = useState(Date.now);
  const display = presentMemoryRevert({
    item,
    entry,
    history: revertHistory,
    requireCompleteHistory: !supportsInputs,
    now: openedAt,
    ...(selected ? { restoredRevisionId: selected } : {}),
  });
  const available = allowed && display.canRevert;
  if (
    (!available ||
      (intent &&
        (item.status !== "active" || intent.expectedHeads[0] !== item.revision.revisionId))) &&
    selected !== null
  ) {
    setSelected(null);
    setIntent(null);
    setError(null);
  }
  function active() {
    return liveDestination() && registry.get(memory.revertResolution.permissionAtom(environmentId));
  }
  async function submit() {
    if (!selected || busy.current || (result && result.status !== "refused") || !active()) return;
    const current = readCurrent();
    const page = readHistory();
    const originals = registry.get(originalsAtom);
    const liveOriginals = AsyncResult.isSuccess(originals)
      ? Option.getOrNull(originals.value)
      : null;
    const resolution = page?.resolutions.find(
      (value) => value.resolution.resolutionId === entry.resolution.resolutionId,
    );
    if (
      !current ||
      !page ||
      (supportsInputs && !liveOriginals) ||
      !resolution ||
      current.memoryId !== item.memoryId ||
      current.memorySpaceId !== item.memorySpaceId ||
      current.status !== "active"
    )
      return;
    if (
      !presentMemoryRevert({
        item: current,
        entry: resolution,
        history:
          supportsInputs && liveOriginals
            ? {
                ...page,
                revisions: liveOriginals.revisions,
                restorableRevisionIds: liveOriginals.restorableRevisionIds ?? [],
              }
            : page,
        requireCompleteHistory: !supportsInputs,
        now: Date.now(),
        restoredRevisionId: selected,
      }).canRevert
    )
      return;
    if (intent && intent.expectedHeads[0] !== current.revision.revisionId) return;
    const input = intent ?? {
      memorySpaceId: current.memorySpaceId,
      memoryId: current.memoryId,
      resolutionId: resolution.resolution.resolutionId,
      restoredRevisionId: selected,
      expectedHeads: [current.revision.revisionId],
      operationId: operationId(),
    };
    setIntent(input);
    busy.current = true;
    setPending(true);
    setError(null);
    await runWithFinally(
      async () => {
        const response = await revert({ environmentId, input });
        if (!active()) return;
        if (AsyncResult.isFailure(response)) {
          setError(gt("Revert request failed. Retry uses the same request."));
        } else if (AsyncResult.isSuccess(response)) {
          setResult(response.value);
          setIntent(null);
          setSelected(null);
          registry.refresh(originalsAtom);
          onSettled();
        }
      },
      () => {
        busy.current = false;
        if (active()) setPending(false);
      },
    );
  }
  return (
    <View>
      <Copy>{display.windowLabel}</Copy>
      {display.timeNotice ? <Copy>{display.timeNotice}</Copy> : null}
      {display.reason ? <Copy>{display.reason}</Copy> : null}
      {supportsInputs && AsyncResult.isFailure(originalsResult) ? (
        <Copy>{gt("Could not load retained originals.")}</Copy>
      ) : null}
      {originalCursor ? (
        <Action
          label={gt("First originals page")}
          disabled={pending}
          onPress={() => {
            setOriginalCursor(undefined);
            setSelected(null);
            setIntent(null);
          }}
        />
      ) : null}
      {supportsInputs && originalPage?.nextCursor ? (
        <Action
          label={gt("Next originals page")}
          disabled={pending}
          onPress={() => {
            setOriginalCursor(originalPage.nextCursor!);
            setSelected(null);
            setIntent(null);
          }}
        />
      ) : null}
      {display.notice ? <Copy>{display.notice}</Copy> : null}
      {!allowed ? <Copy>{gt("Memory write permission is required to revert.")}</Copy> : null}
      {error ? <Copy>{error}</Copy> : null}
      {result ? <Copy>{presentMemoryRevertResult(result).label}</Copy> : null}
      {(!result || result.status === "refused") && available ? (
        <>
          <Copy>{gt("Choose the retained original to restore.")}</Copy>
          {display.restorableRevisionIds.map((id) => {
            const { number, pair } = originalDisplay(revertHistory, id);
            return (
              <View key={id}>
                <Action
                  label={
                    selected === id
                      ? gt("Selected original {number}", { number })
                      : gt("Restore original {number}", { number })
                  }
                  disabled={pending || intent !== null}
                  onPress={() => setSelected(id)}
                />
                <Copy>{pair?.payload?.text ?? gt("Retained original is too large to preview.")}</Copy>
                {pair ? (
                  <Copy>
                    {formatMemoryTime(pair.revision.createdAtUtc, gt, formattingLocale)} ·{" "}
                    {pair.revision.provenance.provider ?? gt("User")} ·{" "}
                    {savedConnectionsById[pair.revision.provenance.environmentId]
                      ?.environmentLabel ?? gt("Unknown device")}
                  </Copy>
                ) : null}
              </View>
            );
          })}
          <Action
            label={intent ? gt("Retry revert request") : gt("Revert resolution")}
            disabled={!selected || pending}
            onPress={() => void submit()}
          />
          <Action
            label={gt("Cancel revert")}
            disabled={pending}
            onPress={() => {
              setSelected(null);
              setIntent(null);
              setError(null);
            }}
          />
        </>
      ) : null}
    </View>
  );
}

function MemorySource({
  environmentId,
  input,
  onClose,
}: {
  readonly environmentId: EnvironmentId;
  readonly input: MemoryReadSourceInput;
  readonly onClose: () => void;
}) {
  const gt = useSafeGT();
  const registry = useContext(RegistryContext);
  const [cursor, setCursor] = useState<string | undefined>();
  const atom = memory.readSource({
    environmentId,
    input: { ...input, ...(cursor ? { cursor } : {}) },
  });
  const result = useAtomValue(atom);
  const page = AsyncResult.isSuccess(result) ? Option.getOrNull(result.value) : null;
  return (
    <SettingsSection title={gt("Original")}>
      <Action label={gt("Close original")} onPress={onClose} />
      <Copy>
        {page
          ? page.messages.map((message) => message.text).join("\n\n")
          : gt("Original unavailable. Check source permissions and the owner's connection.")}
      </Copy>
      <Action label={gt("Refresh original")} onPress={() => registry.refresh(atom)} />
      <Action
        label={gt("Next original page")}
        disabled={!page?.nextCursor}
        onPress={() => setCursor(page?.nextCursor ?? undefined)}
      />
    </SettingsSection>
  );
}

function MemoryReport({ report }: { readonly report: Parameters<typeof presentMemoryReport>[0] }) {
  const gt = useSafeGT();
  const view = presentMemoryReport(report);
  const selectDetail = useSelectWorkspaceDetail();
  const target = view.reportTarget;
  const config = useAtomValue(serverEnvironment.configValueAtom(target?.environmentId ?? null));
  const allowed = useEnvironmentScope(target?.environmentId ?? null, AuthOrchestrationReadScope);
  return (
    <View>
      <Copy>
        {gt("{label} · Automatic attempts: {attempts}", {
          label: view.label,
          attempts: view.automaticAttempts ?? gt("Unknown"),
        })}
      </Copy>
      {target ? (
        <Action
          label={gt("Open report")}
          disabled={!config || !allowed}
          onPress={() => {
            if (readEnvironmentScope(target.environmentId, AuthOrchestrationReadScope))
              selectDetail({
                name: "Thread",
                params: {
                  environmentId: target.environmentId,
                  threadId: target.threadId,
                },
              });
          }}
        />
      ) : null}
    </View>
  );
}

function MemoryStatusRows({ status }: { status: MemorySyncStatus }) {
  const gt = useSafeGT();
  const processing = presentMemoryProcessing(status.processing, status.generationHold);
  const storage = presentMemoryStorage(status.storage);
  return (
    <SettingsSection title={gt("Memory status")}>
      {[
        processing.coverage.label,
        storage.label,
        storage.searchLabel,
        ...storage.reasons,
        processing.pausedLabel,
        processing.checkingLabel,
        processing.heldLabel,
        processing.waitingLabel,
        processing.cleanupLabel,
        processing.receiveLabel,
        processing.reportLabel,
        processing.admissionLabel,
      ]
        .filter(Boolean)
        .map((label) => (
          <Copy key={label}>{label}</Copy>
        ))}
    </SettingsSection>
  );
}

/** Bounded selection on this Settings history page; final approval and claim checks remain server-owned. */
function MemoryReportRetry({
  reports,
  environmentId,
  memorySpaceId,
  memoryId,
}: {
  reports: MemoryHistoryPage["reports"];
  environmentId: EnvironmentId;
  memorySpaceId: MemorySpaceId;
  memoryId: MemoryId;
}) {
  const gt = useSafeGT();
  const registry = useContext(RegistryContext);
  const allowed = useAtomValue(memory.resetReportAttempts.permissionAtom(environmentId));
  const reset = useAtomCommand(memory.resetReportAttempts, { reportFailure: false });
  const live = useMemoryLifetime(environmentId);
  const [selected, setSelected] = useState<ReadonlySet<string>>(new Set());
  const [busy, setBusy] = useState(false);
  const pending = useRef(false);
  const [notice, setNotice] = useState<string | null>(null);
  const candidates = reports.filter((report) =>
    isMemoryReportRetryCandidate(report, environmentId),
  );
  return (
    <>
      {candidates.length ? (
        <Copy>
          {gt(
            "Select up to 32 exhausted failed reports. Resetting attempts lets the delivery worker try again; it does not generate a new report.",
          )}
        </Copy>
      ) : null}
      {candidates.map((report, index) => (
        <SettingsSwitchRow
          key={report.reportId}
          label={gt("Select exhausted report {number}", { number: index + 1 })}
          value={selected.has(report.reportId)}
          disabled={!allowed || busy || (!selected.has(report.reportId) && selected.size >= 32)}
          onValueChange={(value) =>
            setSelected((old) => {
              const next = new Set(old);
              if (value && next.size < 32) next.add(report.reportId);
              else next.delete(report.reportId);
              return next;
            })
          }
        />
      ))}
      {candidates.length ? (
        <Action
          label={gt("Retry selected reports")}
          disabled={!selected.size || !allowed || busy}
          onPress={() => {
            if (
              pending.current ||
              !registry.get(memory.resetReportAttempts.permissionAtom(environmentId))
            )
              return;
            const reportIds = candidates
              .filter((report) => selected.has(report.reportId))
              .slice(0, 32)
              .map((report) => report.reportId);
            if (!reportIds.length) return;
            pending.current = true;
            setBusy(true);
            void reset({ environmentId, input: { memorySpaceId, environmentId, reportIds } })
              .then((result) => {
                if (!live()) return;
                if (result._tag === "Success") {
                  setNotice(presentMemoryReportReset(result.value).label);
                  setSelected(new Set());
                  registry.refresh(
                    memory.history({
                      environmentId,
                      input: { memorySpaceId, memoryId, limit: PAGE_SIZE },
                    }),
                  );
                } else
                  setNotice(
                    gt("Report retry was denied or could not be saved. Review the latest reports."),
                  );
              })
              .finally(() => {
                pending.current = false;
                if (live()) setBusy(false);
              });
          }}
        />
      ) : null}
      {notice ? <Copy>{notice}</Copy> : null}
    </>
  );
}
