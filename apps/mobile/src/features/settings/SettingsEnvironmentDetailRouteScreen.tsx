import { useSafeGT } from "../../i18n/safeGT";
import { GOAT_CONNECT_COMING_SOON, isGoatConnectEnabled } from "@goat/shared/goatConnect";
import { environmentCatalog } from "../../connection/catalog";
import { isGoatConnectOnlyEnvironment } from "../connection/environmentSections";
import { WorktreeCleanupSection } from "./WorktreeCleanupSection";
import { MemoryEnvironmentEntry } from "./SettingsMemoryRouteScreen";
import * as Dialog from "../../components/ui/Dialog";
import { useAtomValue } from "@effect/atom-react";
import { useNavigation, type StaticScreenProps } from "@react-navigation/native";
import {
  AuthProvidersManageScope,
  AuthOrchestrationReadScope,
  PROVIDER_DISPLAY_NAMES,
  type EnvironmentId,
  type ServerProvider,
} from "@goat/contracts";
import { sessionPermissionsUnavailableMessage } from "@goat/shared/authScopeOptions";
import * as Effect from "effect/Effect";
import {
  settleAsyncResult,
  settlePromise,
  squashAtomCommandFailure,
} from "@goat/client-runtime/state/runtime";
import { AsyncResult } from "effect/reactivity";
import { useEffect, useRef, useState, type ReactNode } from "react";
import { Platform, View } from "react-native";
import { KeyboardAvoidingView } from "react-native-keyboard-controller";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { AppText as Text } from "../../components/ui/AppText";
import { ProviderIcon } from "../../components/ProviderIcon";
import { ScreenScrollView } from "../../components/ui/ScreenScrollView";
import { appAtomRegistry } from "../../state/atom-registry";
import { environmentPresentations } from "../../state/presentation";
import { serverEnvironment } from "../../state/server";
import { environmentSession, useEnvironmentScope, readEnvironmentScope } from "../../state/session";
import { useAtomCommand } from "../../state/use-atom-command";
import { useRemoteConnections } from "../../state/use-remote-environment-registry";
import { ConnectionEnvironmentRow } from "../connection/ConnectionEnvironmentRow";
import { ComputerUseHostReadiness } from "./computerUse/ComputerUseReadiness";
import { DirectConnectionSection } from "./DirectConnectionSection";
import { EnvironmentRoutesSection } from "./EnvironmentRoutesSection";
import { OutdatedServerUpdateSection } from "./OutdatedServerUpdateSection";
import { SettingsActionRow } from "./components/SettingsActionRow";
import { SettingsScreen } from "./components/SettingsScreen";
import { SettingsSection } from "./components/SettingsSection";
import {
  canMaintainEnvironment,
  canUpdateEnvironmentProvider,
  supportsEnvironmentUpdate,
} from "./environment-maintenance";
import { checkEnvironmentUpdate } from "./environmentUpdateCheck";
import { useSettingsEnvironmentFilter } from "./settings-environment-filter";

export function SettingsEnvironmentDetailRouteScreen({
  route,
}: StaticScreenProps<{
  readonly environmentId: EnvironmentId;
}>) {
  return (
    <EnvironmentDetail
      key={route.params.environmentId}
      environmentId={route.params.environmentId}
    />
  );
}

function EnvironmentDetail({ environmentId }: { readonly environmentId: EnvironmentId }) {
  const gt = useSafeGT();
  const insets = useSafeAreaInsets();
  const navigation = useNavigation();
  const { selectedIds, toggleEnvironment } = useSettingsEnvironmentFilter();
  const connections = useRemoteConnections();
  const environment = connections.connectedEnvironments.find(
    (entry) => entry.environmentId === environmentId,
  );
  const config = useAtomValue(serverEnvironment.configValueAtom(environmentId));
  const session = useAtomValue(environmentSession.sessionStateValueAtom(environmentId));
  const sessionResult = useAtomValue(environmentSession.sessionStateAtom(environmentId));
  const updateState = useAtomValue(serverEnvironment.updateStateAtom(environmentId));
  const outdated =
    useAtomValue(environmentPresentations.presentationAtom(environmentId))?.entry
      .serverUpdateRequired === true;
  const updateServer = useAtomCommand(serverEnvironment.updateServer);
  const updateProvider = useAtomCommand(serverEnvironment.updateProvider);
  const refreshProviders = useAtomCommand(serverEnvironment.refreshProviders);
  const [connectionExpanded, setConnectionExpanded] = useState(false);
  const [pending, setPending] = useState<string | null>(null);
  const pendingRef = useRef(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [release, setRelease] = useState<{
    fromVersion: string;
    targetVersion: string | null;
  } | null>(null);
  const checkController = useRef<AbortController | null>(null);
  useEffect(() => () => checkController.current?.abort(), []);

  const catalog = useAtomValue(environmentCatalog.catalogValueAtom);
  const connectUnavailable =
    !isGoatConnectEnabled() && isGoatConnectOnlyEnvironment(catalog.entries.get(environmentId));
  const connected = environment?.isEnabled === true && environment.connectionState === "connected";
  const allowed =
    !AsyncResult.isFailure(sessionResult) && canMaintainEnvironment(session, connected);
  const running = updateState.status === "running";
  const providerBusy =
    config?.providers.some(
      (provider) =>
        provider.updateState?.status === "running" || provider.updateState?.status === "queued",
    ) ?? false;
  const canManageProviders = useEnvironmentScope(environmentId, AuthProvidersManageScope);
  const canRead = useEnvironmentScope(environmentId, AuthOrchestrationReadScope);
  const busy = !connected || pending !== null || running || providerBusy;
  const disabled = !allowed || busy;
  const version = config?.environment.serverVersion;
  const checkedRelease = release?.fromVersion === version ? release : null;
  const capabilities = config?.environment.capabilities;

  async function run(label: string, action: () => Promise<void>) {
    if (pendingRef.current) return;
    pendingRef.current = true;
    setPending(label);
    setError(null);
    setNotice(null);
    const result = await settlePromise(action);
    pendingRef.current = false;
    setPending(null);
    if (AsyncResult.isFailure(result)) {
      const cause = squashAtomCommandFailure(result);
      setError(
        cause instanceof Error
          ? cause.message
          : gt("The action could not be completed. Try again."),
      );
    }
  }

  function requestServerUpdate() {
    const targetVersion = checkedRelease?.targetVersion;
    if (disabled || !targetVersion || !capabilities || !supportsEnvironmentUpdate(capabilities))
      return;
    const environmentName = environment?.environmentLabel ?? gt("environment");
    Dialog.alert(
      gt("Update {name}?", { name: environmentName }),
      capabilities.serverSelfUpdate === "desktop-managed"
        ? gt(
            "Install GOAT {version}. The desktop app will close and relaunch. Running threads may be interrupted.",
            { version: targetVersion },
          )
        : gt(
            "Install GOAT {version}. The server will restart and reconnect. Running threads may be interrupted.",
            { version: targetVersion },
          ),
      [
        { text: gt("Cancel"), style: "cancel" },
        {
          text: gt("Update"),
          onPress: () =>
            void run("server", async () => {
              if (
                AsyncResult.isFailure(
                  appAtomRegistry.get(environmentSession.sessionStateAtom(environmentId)),
                ) ||
                !canMaintainEnvironment(
                  appAtomRegistry.get(environmentSession.sessionStateValueAtom(environmentId)),
                  connected,
                )
              )
                return;
              const result = await updateServer({
                environmentId,
                input: {
                  targetVersion,
                  // The person confirmed that running threads may be interrupted.
                  confirmReplacement: true,
                  ...(capabilities.serverUpdateThreadContinuation &&
                  config?.settings.continueThreadsAfterServerUpdate
                    ? { continueRunningThreads: true }
                    : {}),
                },
              });
              if (AsyncResult.isFailure(result)) throw squashAtomCommandFailure(result);
              setRelease(null);
              setNotice(gt("Updated to {version}.", { version: result.value.targetVersion }));
            }),
        },
      ],
    );
  }

  function requestProviderUpdate(provider: ServerProvider) {
    if (
      busy ||
      !readEnvironmentScope(environmentId, AuthProvidersManageScope) ||
      !canUpdateEnvironmentProvider(provider)
    )
      return;
    void run(provider.instanceId, async () => {
      const result = await updateProvider({
        environmentId,
        input: {
          provider: provider.driver,
          instanceId: provider.instanceId,
        },
      });
      if (AsyncResult.isFailure(result)) throw squashAtomCommandFailure(result);
    });
  }

  return (
    <SettingsScreen title={environment?.environmentLabel ?? gt("Environment")}>
      <KeyboardAvoiding>
        <ScreenScrollView
          contentInsetAdjustmentBehavior="automatic"
          // The Direct addresses field stays above the keyboard (#4775).
          automaticallyAdjustKeyboardInsets={Platform.OS === "ios"}
          keyboardShouldPersistTaps="handled"
          className="flex-1"
          contentContainerClassName="gap-6 px-5 pt-4"
          contentContainerStyle={{ paddingBottom: Math.max(insets.bottom, 18) + 18 }}
        >
          {!environment ? (
            <Text className="text-base text-foreground-muted">
              {gt("This environment is no longer saved on this device.")}
            </Text>
          ) : (
            <>
              <SettingsSection title={gt("Connection")}>
                <ConnectionEnvironmentRow
                  environment={environment}
                  expanded={connectionExpanded}
                  onToggle={() => setConnectionExpanded((value) => !value)}
                  onReconnect={connections.onReconnectEnvironment}
                  onRemove={connections.onRemoveEnvironmentPress}
                  onSetEnabled={connections.onSetEnvironmentEnabled}
                  onUpdate={connections.onUpdateEnvironment}
                />
              </SettingsSection>
              <DirectConnectionSection
                environmentId={environmentId}
                machineLabel={environment.environmentLabel}
                connected={connected}
                onReconnect={() => void connections.onReconnectEnvironment(environmentId)}
              />
              {connected && canRead ? (
                <ComputerUseHostReadiness
                  environmentId={environmentId}
                  machine={environment?.environmentLabel}
                />
              ) : null}
              <EnvironmentRoutesSection
                environmentId={environmentId}
                connected={connected}
                onAddRoute={() =>
                  navigation.navigate("SettingsEnvironmentNew", { routeFor: environmentId })
                }
              />
              {outdated ? (
                <OutdatedServerUpdateSection
                  environmentId={environmentId}
                  label={environment.environmentLabel}
                />
              ) : !connected ? (
                <Text className="px-2 text-sm text-foreground-muted">
                  {connectUnavailable
                    ? `${GOAT_CONNECT_COMING_SOON.title} · ${GOAT_CONNECT_COMING_SOON.status}. ${GOAT_CONNECT_COMING_SOON.description}`
                    : gt("Connect this environment to manage it.")}
                </Text>
              ) : !allowed ? (
                <Text className="px-2 text-sm text-foreground-muted">
                  {AsyncResult.isFailure(sessionResult) || session === null || !session.authenticated
                    ? sessionPermissionsUnavailableMessage({
                        connected,
                        failed: AsyncResult.isFailure(sessionResult),
                        rejected:
                          !AsyncResult.isFailure(sessionResult) && session?.authenticated === false,
                      })
                    : gt("This connection does not have permission to manage the environment.")}
                </Text>
              ) : null}
              {error ? (
                <Text selectable className="px-2 text-sm text-danger-foreground">
                  {error}
                </Text>
              ) : null}
              {notice ? <Text className="px-2 text-sm text-foreground-muted">{notice}</Text> : null}
              {config && !outdated ? (
                <>
                  <MemoryEnvironmentEntry environmentId={environmentId} />
                  {config.environment.capabilities.storageCleanup === true ? (
                    <WorktreeCleanupSection
                      environmentId={environmentId}
                      settings={config.settings.storageCleanup}
                    />
                  ) : null}
                  <SettingsSection title={gt("GOAT")}>
                    <View className="gap-1 p-4">
                      <Text className="text-base text-foreground">
                        {gt("Version {version}", { version: version ?? "" })}
                      </Text>
                      {running ? (
                        <Text className="text-sm text-foreground-muted">
                          {updateState.stage === "resuming"
                            ? gt("Restarting and reconnecting…")
                            : gt("Downloading update…")}
                        </Text>
                      ) : updateState.status === "failed" ? (
                        <Text selectable className="text-sm text-danger-foreground">
                          {updateState.message}
                        </Text>
                      ) : null}
                      {checkedRelease ? (
                        <Text className="text-sm text-foreground-muted">
                          {checkedRelease.targetVersion
                            ? gt("Version {version} is available.", {
                                version: checkedRelease.targetVersion,
                              })
                            : gt("You are up to date.")}
                        </Text>
                      ) : null}
                      {checkedRelease?.targetVersion &&
                      !supportsEnvironmentUpdate(config.environment.capabilities) ? (
                        <Text className="text-sm text-foreground-muted">
                          {capabilities?.serverSelfUpdate === "desktop-managed"
                            ? gt("Update the desktop app on this machine.")
                            : gt("Update and restart GOAT on this machine.")}
                        </Text>
                      ) : null}
                    </View>
                    <SettingsActionRow
                      icon="arrow.clockwise"
                      label={gt("Check for updates")}
                      disabled={disabled}
                      loading={pending === "check"}
                      onPress={() => {
                        if (disabled) return;
                        void run("check", async () => {
                          const controller = new AbortController();
                          checkController.current = controller;
                          const fromVersion = config.environment.serverVersion;
                          const result = await settleAsyncResult(() =>
                            Effect.runPromiseExit(checkEnvironmentUpdate(fromVersion), {
                              signal: controller.signal,
                            }),
                          );
                          checkController.current = null;
                          // `run` owns the error message, so a failed lookup rethrows to it.
                          if (AsyncResult.isFailure(result)) throw squashAtomCommandFailure(result);
                          setRelease({ fromVersion, targetVersion: result.value });
                        });
                      }}
                    />
                    {checkedRelease?.targetVersion &&
                    supportsEnvironmentUpdate(config.environment.capabilities) ? (
                      <SettingsActionRow
                        icon="arrow.up.circle"
                        label={gt("Update to {version}", { version: checkedRelease.targetVersion })}
                        disabled={disabled}
                        loading={pending === "server" || running}
                        onPress={requestServerUpdate}
                      />
                    ) : null}
                  </SettingsSection>
                  <SettingsSection title={gt("Providers")}>
                    <SettingsActionRow
                      icon="arrow.clockwise"
                      label={gt("Refresh providers")}
                      disabled={busy || !canRead}
                      loading={pending === "refresh"}
                      onPress={() => {
                        if (busy || !canRead) return;
                        void run("refresh", async () => {
                          if (!readEnvironmentScope(environmentId, AuthOrchestrationReadScope))
                            return;
                          const result = await refreshProviders({
                            environmentId,
                            input: { refreshModels: true },
                          });
                          if (AsyncResult.isFailure(result)) throw squashAtomCommandFailure(result);
                          setNotice(gt("Provider status refreshed."));
                        });
                      }}
                    />
                    {config.providers
                      .filter((provider) => provider.enabled)
                      .map((provider) => {
                        const authSource = provider.authSourceInstanceId
                          ? config.providers.find(
                              (candidate) => candidate.instanceId === provider.authSourceInstanceId,
                            )
                          : undefined;
                        const siblingName =
                          authSource?.displayName ??
                          (authSource ? PROVIDER_DISPLAY_NAMES[authSource.driver] : undefined) ??
                          provider.authSourceInstanceId;
                        const needsSiblingSignIn =
                          provider.authSourceInstanceId !== undefined && provider.status !== "ready";
                        return (
                          <View key={provider.instanceId}>
                            <View className="gap-1 p-4">
                              <View className="flex-row items-center gap-2">
                                <ProviderIcon
                                  provider={provider.driver}
                                  iconUrl={provider.iconUrl}
                                  size={18}
                                />
                                <Text className="min-w-0 flex-1 text-base font-goat-medium text-foreground">
                                  {provider.displayName ?? provider.driver}
                                </Text>
                              </View>
                              <Text className="text-sm text-foreground-muted">
                                {provider.installed
                                  ? (provider.version ?? gt("Version unknown"))
                                  : gt("Not installed")}
                                {provider.versionAdvisory?.latestVersion
                                  ? ` · ${gt("Latest {version}", { version: provider.versionAdvisory.latestVersion })}`
                                  : ""}
                              </Text>
                              {provider.updateState && provider.updateState.status !== "idle" ? (
                                <Text
                                  selectable
                                  className={
                                    provider.updateState.status === "failed"
                                      ? "text-sm text-danger-foreground"
                                      : "text-sm text-foreground-muted"
                                  }
                                >
                                  {provider.updateState.message ??
                                    gt("Update {status}", { status: provider.updateState.status })}
                                </Text>
                              ) : null}
                              {provider.compatibilityAdvisory?.message ? (
                                <Text selectable className="text-sm text-foreground-muted">
                                  {provider.compatibilityAdvisory.message}
                                </Text>
                              ) : null}
                              {provider.unavailableReason || provider.message ? (
                                <Text selectable className="text-sm text-foreground-muted">
                                  {provider.unavailableReason ?? provider.message}
                                </Text>
                              ) : null}
                              {needsSiblingSignIn ? (
                                <Text className="text-sm text-foreground-muted">
                                  {gt("Signs in with {provider}.", { provider: siblingName ?? "" })}
                                </Text>
                              ) : null}
                              {provider.versionAdvisory?.status === "behind_latest" &&
                              !provider.versionAdvisory.canUpdate ? (
                                <Text className="text-sm text-foreground-muted">
                                  {gt("Update this provider on the environment's machine.")}
                                </Text>
                              ) : null}
                            </View>
                            {needsSiblingSignIn ? (
                              <SettingsActionRow
                                icon="person.crop.circle"
                                label={gt("Open {provider} account sign-in", {
                                  provider: siblingName ?? "",
                                })}
                                onPress={() => {
                                  if (selectedIds !== null && !selectedIds.has(environmentId)) {
                                    toggleEnvironment(environmentId);
                                  }
                                  navigation.navigate("SettingsProviderAccounts");
                                }}
                              />
                            ) : null}
                            {canUpdateEnvironmentProvider(provider) ? (
                              <SettingsActionRow
                                icon="arrow.up.circle"
                                label={gt("Update {provider}", {
                                  provider: provider.displayName ?? provider.driver,
                                })}
                                disabled={busy || !canManageProviders}
                                loading={pending === provider.instanceId}
                                onPress={() => requestProviderUpdate(provider)}
                              />
                            ) : null}
                          </View>
                        );
                      })}
                  </SettingsSection>
                </>
              ) : null}
            </>
          )}
        </ScreenScrollView>
      </KeyboardAvoiding>
    </SettingsScreen>
  );
}

/**
 * iOS needs the scroll view directly under the native header for its keyboard insets. Android's KeyboardProvider
 * turns off the system IME resize, so the page avoids the keyboard itself (as NoteRouteScreen does).
 */
function KeyboardAvoiding({ children }: { readonly children: ReactNode }) {
  return Platform.OS === "android" ? (
    <KeyboardAvoidingView automaticOffset behavior="height" className="flex-1">
      {children}
    </KeyboardAvoidingView>
  ) : (
    <>{children}</>
  );
}
