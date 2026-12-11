import { useSafeGT } from "../../i18n/safeGT";
import { evaluateMobileHubCandidate } from "@goat2/client";
import { GOAT_CONNECT_COMING_SOON, isGoatConnectEnabled } from "@goat2/client/goat-connect";
import { environmentCatalog } from "../../connection/catalog";
import { isGoatConnectOnlyEnvironment } from "../connection/environmentSections";
import { selectHubEnvironmentId } from "../connection/hubEnvironment";
import { useStoredHubEnvironment } from "../connection/useStoredHubEnvironment";
import { Button } from "../../components/ui/Button";
import { WorktreeCleanupSection } from "./WorktreeCleanupSection";
import { MemoryEnvironmentEntry } from "./SettingsMemoryEntryPoints";
import * as Dialog from "../../components/ui/Dialog";
import { useAtomValue } from "@effect/atom-react";
import { useNavigation, type StaticScreenProps } from "@react-navigation/native";
import {
  AuthProvidersManageScope,
  AuthOrchestrationReadScope,
  PROVIDER_DISPLAY_NAMES,
  resolveEnvironmentMachineKind,
  type EnvironmentId,
  type ServerProvider,
} from "@goat2/contracts";
import { sessionPermissionsUnavailableMessage } from "@goat2/shared/authScopeOptions";
import { settlePromise, squashAtomCommandFailure } from "@goat2/client-runtime/state/runtime";
import { AsyncResult } from "effect/reactivity";
import { useRef, useState, type ReactNode } from "react";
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
import { checkEnvironmentUpdateCommand } from "./environmentUpdateCheck";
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
  const savedHub = useStoredHubEnvironment();
  const environment = connections.connectedEnvironments.find(
    (entry) => entry.environmentId === environmentId,
  );
  const localEnvironments = connections.connectedEnvironments.filter((entry) => !entry.isRelayManaged);
  const currentHubId = selectHubEnvironmentId(localEnvironments, savedHub.storedHubId);
  const currentHub =
    localEnvironments.find((entry) => entry.environmentId === currentHubId) ?? null;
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
  const checkUpdate = useAtomCommand(checkEnvironmentUpdateCommand, { reportFailure: false });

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
  const hubCandidate =
    environment !== undefined
      ? evaluateMobileHubCandidate({
          target: {
            environmentId: String(environment.environmentId),
            label: environment.environmentLabel,
            connectionState: environment.connectionState,
            isEnabled: environment.isEnabled,
            machineKind: resolveEnvironmentMachineKind(config ?? null),
            serverUpdateRequired: outdated,
          },
          currentHub:
            currentHub !== null
              ? {
                  environmentId: String(currentHub.environmentId),
                  label: currentHub.environmentLabel,
                  connectionState: currentHub.connectionState,
                  isEnabled: currentHub.isEnabled,
                }
              : null,
        })
      : null;

  function requestSetAsHub() {
    if (!environment || !hubCandidate || !hubCandidate.canSetAsHub || pending !== null) return;
    const targetName = environment.environmentLabel;
    const currentName = currentHub?.environmentLabel ?? gt("your current Hub");
    const baseBody = hubCandidate.currentHubOffline
      ? gt(
          "{current} is currently offline. Make {target} your primary Hub? {current} stays saved on this phone and will reconnect when it returns.",
          { current: currentName, target: targetName },
        )
      : gt(
          "Move primary Hub routing from {current} to {target}? {current} stays saved on this phone and active threads finish where they started.",
          { current: currentName, target: targetName },
        );
    const sleepNote = hubCandidate.sleepProne
      ? `\n\n${gt("Laptops sleep when closed. Hub works best on an always-on machine like a Mac Studio, Mac mini, or Linux server.")}`
      : "";
    Dialog.alert(
      gt("Set {name} as Hub?", { name: targetName }),
      `${baseBody}${sleepNote}`,
      [
        { text: gt("Cancel"), style: "cancel" },
        {
          text: gt("Set as Hub"),
          onPress: () =>
            void run("hub", async () => {
              await savedHub.setHubEnvironment(environment.environmentId);
              setNotice(gt("{name} is now your Hub.", { name: targetName }));
            }),
        },
      ],
    );
  }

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
                  isHub={localEnvironments.length >= 2 && hubCandidate?.isCurrentHub === true}
                  expanded={connectionExpanded}
                  onToggle={() => setConnectionExpanded((value) => !value)}
                  onReconnect={connections.onReconnectEnvironment}
                  onRemove={connections.onRemoveEnvironmentPress}
                  onSetEnabled={connections.onSetEnvironmentEnabled}
                  onUpdate={connections.onUpdateEnvironment}
                />
              </SettingsSection>
              {hubCandidate !== null && !environment.isRelayManaged ? (
                <SettingsSection title={gt("Hub role")}>
                  <View
                    testID="environment-hub-role-card"
                    className="gap-3 rounded-[24px] bg-grouped-card p-4"
                  >
                    <View className="flex-row items-center justify-between gap-2">
                      <Text className="font-goat-semibold text-base text-foreground">
                        {hubCandidate.isCurrentHub ? gt("Current Hub") : gt("Secondary machine")}
                      </Text>
                      {hubCandidate.isCurrentHub ? (
                        <View className="rounded-full bg-foreground px-2.5 py-0.5">
                          <Text className="font-goat-semibold text-2xs text-screen">
                            {gt("Hub")}
                          </Text>
                        </View>
                      ) : null}
                    </View>
                    <Text className="text-sm leading-snug text-foreground-muted">
                      {gt("Always-on primary machine that coordinates your fleet, mobile sync, and bots.")}
                    </Text>
                    {!hubCandidate.isCurrentHub ? (
                      <>
                        {hubCandidate.sleepProne && hubCandidate.canSetAsHub ? (
                          <Text className="text-xs leading-snug text-foreground-muted">
                            {gt("Laptops sleep when closed. Hub works best on an always-on machine like a Mac Studio, Mac mini, or Linux server.")}
                          </Text>
                        ) : null}
                        {!hubCandidate.canSetAsHub ? (
                          <Text
                            testID="environment-hub-disabled-reason"
                            className="text-xs leading-snug text-foreground-muted"
                          >
                            {hubCandidate.disabledReason === "disabled"
                              ? gt("Enable this machine before setting it as Hub.")
                              : hubCandidate.disabledReason === "outdated"
                                ? gt("Update GOAT on this machine before setting it as Hub.")
                                : gt("Connect this machine before setting it as Hub.")}
                          </Text>
                        ) : null}
                        <Button
                          label={gt("Set as Hub")}
                          tone="contrast"
                          fullWidth
                          disabled={!hubCandidate.canSetAsHub || pending !== null}
                          loading={pending === "hub"}
                          onPress={requestSetAsHub}
                        />
                      </>
                    ) : null}
                  </View>
                </SettingsSection>
              ) : null}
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
                          const fromVersion = config.environment.serverVersion;
                          // The host says which release it would install (#4771).
                          const result = await checkUpdate({ environmentId, input: undefined });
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
