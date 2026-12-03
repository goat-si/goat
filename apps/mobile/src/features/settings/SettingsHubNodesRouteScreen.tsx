import {
  useHubDeviceText,
  useHubChildSetupText,
  useHubNodeClassMessages,
} from "./hubDeviceMessages";
import { useFormattingLocale, useGT } from "../../i18n/I18nProvider";
import { isGoatConnectEnabled } from "@goat/shared/goatConnect";
import { useAtomValue } from "@effect/atom-react";
import {
  cloudAutoJoinSaveError,
  connectHubProxySaveError,
  disposableConsentEnded,
  disposableSwitchSaveError,
  hubDeviceList,
} from "@goat/client-runtime/hub-devices";
import {
  canRemoveHubNode,
  hubNodeClassView,
  hubNodeLastSeenLabel,
  hubNodeRemovalInput,
  hubNodeRouteLabel,
  isHubMachinesUnsupportedError,
  isHubNodesUnsupportedError,
} from "@goat/client-runtime/hub-nodes";
import { hubDeviceFacts, hubSnapshot } from "@goat/client-runtime/state/hub-fleet";
import { hubRelayWarningLabel } from "@goat/client-runtime/state/hub-link-traffic";
import {
  isAtomCommandInterrupted,
  squashAtomCommandFailure,
  type AtomCommandResult,
} from "@goat/client-runtime/state/runtime";
import type { EnvironmentId, HubNode } from "@goat/contracts";
import { useEffect, useState } from "react";
import { Pressable, View } from "react-native";
import { useEnvironments, type EnvironmentPresentation } from "../../state/environments";
import { AppText as Text } from "../../components/ui/AppText";
import { Button } from "../../components/ui/Button";
import { ScreenScrollView as ScrollView } from "../../components/ui/ScreenScrollView";
import { ThemedSwitch } from "../../components/ui/ThemedSwitch";
import { useEnvironmentQuery } from "../../state/query";
import { serverEnvironment } from "../../state/server";
import { useAtomCommand } from "../../state/use-atom-command";
import { SettingsScreen } from "./components/SettingsScreen";
import { HubChildSetup } from "./HubChildSetup";
import { HubAccessNotice } from "./HubAccessNotice";
import { useSettingsEnvironmentFilter } from "./settings-environment-filter";

export function SettingsHubNodesRouteScreen() {
  const gt = useGT();
  const { selectedTargets, selectedIds } = useSettingsEnvironmentFilter();
  const { environments } = useEnvironments();
  const targets = environments.filter(
    (target) => selectedIds === null || selectedIds.has(target.environmentId),
  );
  return (
    <SettingsScreen title={gt("Hub devices")}>
      <HubNodesSelection
        key={JSON.stringify(selectedIds === null ? null : [...selectedIds].sort())}
        targets={targets}
        connectedTargets={selectedTargets}
      />
    </SettingsScreen>
  );
}

function HubNodesSelection({
  targets,
  connectedTargets,
}: {
  readonly targets: readonly Pick<EnvironmentPresentation, "environmentId" | "label">[];
  readonly connectedTargets: readonly Pick<EnvironmentPresentation, "environmentId" | "label">[];
}) {
  const gt = useGT();
  const locale = useFormattingLocale();
  // Retain the choice across disconnects; only an explicit Settings filter change resets it.
  const [choice, setChoice] = useState(() => (targets.length === 1 ? targets[0]! : null));
  const hub = connectedTargets.find((target) => target.environmentId === choice?.environmentId);
  const label =
    targets.find((target) => target.environmentId === choice?.environmentId)?.label ??
    choice?.label;
  return (
    // One scroll container: the header inset applies to the chooser, and a long chooser scrolls
    // with the devices instead of crowding them out.
    <ScrollView
      contentInsetAdjustmentBehavior="automatic"
      className="flex-1"
      contentContainerClassName="gap-4 p-5 pb-10"
    >
      {targets.length > 1 ||
      (targets.length === 1 && targets[0]?.environmentId !== choice?.environmentId) ? (
        <View className="gap-2">
          <Text className="text-sm text-foreground-muted">{gt("Choose a hub")}</Text>
          {targets.map((target) => {
            const isConnected = connectedTargets.some(
              (connected) => connected.environmentId === target.environmentId,
            );
            const state = isConnected ? gt("Connected") : gt("Not connected");
            return (
              <Pressable
                key={target.environmentId}
                accessibilityRole="radio"
                accessibilityLabel={gt("Use hub {hub}, {status}", {
                  hub: target.label,
                  status: state.toLocaleLowerCase(locale),
                })}
                accessibilityState={{ checked: target.environmentId === choice?.environmentId }}
                onPress={() => setChoice(target)}
                className="min-h-12 justify-center rounded-xl bg-grouped-card px-4 py-2"
              >
                <Text className="text-foreground">{target.label}</Text>
                <Text className="text-sm text-foreground-muted">{state}</Text>
              </Pressable>
            );
          })}
        </View>
      ) : null}
      {choice ? (
        <Text className="font-goat-medium text-foreground">
          {gt("Hub: {hub}", { hub: label ?? choice.label })}
        </Text>
      ) : null}
      {hub ? (
        <HubDevicesList
          key={hub.environmentId}
          environmentId={hub.environmentId}
          label={label ?? hub.label}
        />
      ) : (
        <Text className="text-foreground-muted">
          {choice
            ? gt("{hub} is disconnected. Reconnect to manage its devices.", {
                hub: label ?? choice.label,
              })
            : targets.length > 0
              ? gt("Choose a hub to see its devices.")
              : gt("Select a connected hub in Settings to see its devices.")}
        </Text>
      )}
    </ScrollView>
  );
}

/** Web's host-status period: each read samples CPU and asks every SSH host. */
const SETUP_REFRESH_MS = 15_000;
const STATUS_REFRESH_MS = 60_000;

/** When the consent ends, or that it ended; a phone renews it by turning the switch off and on. */
function consentText(
  gt: ReturnType<typeof useGT>,
  locale: string,
  value: { readonly enabled: boolean; readonly expiresAt: string | null },
  nowMs: number,
): string {
  if (!value.enabled) return "";
  if (disposableConsentEnded(value, nowMs))
    return gt("Consent has ended: turn the switch off and on to renew it for 30 days.");
  return value.expiresAt === null
    ? ""
    : gt("Consent ends {time}.", { time: new Date(value.expiresAt).toLocaleString(locale) });
}

/** A disposable machine's class, Pen membership and who attached it, as web shows them as badges. */
function HubNodeClass({ node, now }: { readonly node: HubNode; readonly now: number }) {
  const messages = useHubNodeClassMessages();
  const view = hubNodeClassView(node.machineClass, now, messages);
  if (view === undefined) return null;
  return (
    <Text
      className={
        node.machineClass?.class === "disposable"
          ? "text-sm text-foreground-muted"
          : "text-sm text-warning-foreground"
      }
    >
      {[...view.badges.map((badge) => badge.label), view.detail].join(" · ")}
    </Text>
  );
}

/** The hub's machines with their OpenCodex link, as Settings → Hub shows them on desktop and web. */
function HubDevicesList({
  environmentId,
  label,
}: {
  readonly environmentId: EnvironmentId;
  readonly label: string;
}) {
  const gt = useGT();
  const locale = useFormattingLocale();
  const listed = useEnvironmentQuery(serverEnvironment.hubNodesLive({ environmentId, input: {} }));
  const status = useEnvironmentQuery(serverEnvironment.hostStatus({ environmentId, input: {} }));
  const machines = useEnvironmentQuery(
    serverEnvironment.hubMachinesList({ environmentId, input: {} }),
  );
  const { environments } = useEnvironments();
  const hubSettings =
    environments.find((entry) => entry.environmentId === environmentId)?.serverConfig?.settings
      .hub ?? null;
  const hosts = status.data?.hosts ?? [];
  const unsupported = isHubNodesUnsupportedError(listed.cause);
  const machinesUnsupported = isHubMachinesUnsupportedError(machines.cause);
  const snapshot = hubSnapshot(
    hosts.map((entry) => ({ key: entry.host ?? "", label: entry.host ?? label, entry })),
  );
  // This environment's own warning, whichever machine the snapshot names as Home.
  const deviceText = useHubDeviceText();
  const relayWarning = hubRelayWarningLabel(
    hosts.find((entry) => entry.host === null)?.metrics?.opencodex?.link.relayWarning ?? null,
    deviceText.link,
  );
  const childText = useHubChildSetupText();
  const rows = hubDeviceList({
    childText,
    nodes: listed.data?.nodes ?? null,
    snapshot,
    hosts,
    statusCurrent: status.isSuccess,
  });
  // Host status is a one-shot read; reread it while shown, so a CLI that appears or vanishes shows,
  // and faster while a setup, or its verification, is moving.
  const settingUp = rows.some((row) => row.childSetup?.tone === "progress");
  const refreshStatus = status.refresh;
  useEffect(() => {
    const timer = setInterval(refreshStatus, settingUp ? SETUP_REFRESH_MS : STATUS_REFRESH_MS);
    return () => clearInterval(timer);
  }, [settingUp, refreshStatus]);
  const canCheck = useAtomValue(serverEnvironment.checkHubNodes.permissionAtom(environmentId));
  const canRemove = useAtomValue(serverEnvironment.removeHubNode.permissionAtom(environmentId));
  const canDismiss = useAtomValue(
    serverEnvironment.dismissHubNodeNotice.permissionAtom(environmentId),
  );
  const check = useAtomCommand(serverEnvironment.checkHubNodes, { reportFailure: false });
  const remove = useAtomCommand(serverEnvironment.removeHubNode, { reportFailure: false });
  const dismiss = useAtomCommand(serverEnvironment.dismissHubNodeNotice, { reportFailure: false });
  const canConfigure = useAtomValue(serverEnvironment.updateSettings.permissionAtom(environmentId));
  const updateSettings = useAtomCommand(serverEnvironment.updateSettings, { reportFailure: false });
  const canOptIn = useAtomValue(
    serverEnvironment.setHubDeviceChildOptIn.permissionAtom(environmentId),
  );
  const setOptIn = useAtomCommand(serverEnvironment.setHubDeviceChildOptIn, {
    reportFailure: false,
  });
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 60_000);
    return () => clearInterval(timer);
  }, []);
  const run = async (key: string, action: () => Promise<AtomCommandResult<unknown, unknown>>) => {
    if (busy !== null) return;
    setBusy(key);
    setError(null);
    const result = await action();
    setBusy(null);
    setNow(Date.now());
    if (result._tag === "Failure" && !isAtomCommandInterrupted(result)) {
      const failure = squashAtomCommandFailure(result);
      setError(failure instanceof Error ? failure.message : gt("The hub request failed."));
    }
  };
  const linkKnown = status.isSuccess;
  // An older hub drops the field and answers on, since it always joins its cloud machines.
  const saveCloudAutoJoin = (autoJoinCloudMachines: boolean) =>
    void run("cloud-auto-join", async () => {
      const result = await updateSettings({
        environmentId,
        input: { patch: { hub: { autoJoinCloudMachines } } },
      });
      if (result._tag === "Success")
        setError(
          cloudAutoJoinSaveError(autoJoinCloudMachines, result.value.hub.autoJoinCloudMachines) ===
            null
            ? null
            : gt(
                "This hub runs an older GOAT that always joins its cloud machines. Update GOAT there to turn this off.",
              ),
        );
      return result;
    });
  return (
    <View className="gap-4">
      <HubAccessNotice environmentId={environmentId} label={label} />
      <Text className="text-sm text-foreground-muted">
        {gt("Add devices from the hub's Settings on desktop or web.")}
      </Text>
      {hubSettings === null ? null : (
        <View className="flex-row items-center gap-3 rounded-xl bg-grouped-card p-4">
          <View className="flex-1 gap-1">
            <Text className="text-foreground">{gt("Join new cloud machines")}</Text>
            <Text className="text-sm text-foreground-muted">
              {gt(
                "A cloud machine this hub creates joins as a Child the first time it is used: GOAT installs OpenCodex and Codex, links it, and verifies one request through Home. Off: new machines stay standalone, and linked ones stay linked.",
              )}
            </Text>
          </View>
          <ThemedSwitch
            accessibilityLabel={gt("Join new cloud machines")}
            value={hubSettings.autoJoinCloudMachines}
            disabled={!canConfigure || !hubSettings.enabled || busy !== null}
            onValueChange={saveCloudAutoJoin}
          />
        </View>
      )}
      {hubSettings !== null && machinesUnsupported && (
        <View className="gap-1 rounded-xl bg-grouped-card p-4">
          <Text className="text-foreground">{gt("Attach disposable machines")}</Text>
          <Text className="text-sm text-foreground-muted">
            {gt("Update GOAT on this hub to attach disposable machines.")}
          </Text>
        </View>
      )}
      {hubSettings?.attachDisposableMachines && !machinesUnsupported && (
        <View className="gap-3 rounded-xl bg-grouped-card p-4">
          <View className="flex-row items-center gap-3">
            <View className="flex-1 gap-1">
              <Text className="text-foreground">{gt("Attach disposable machines")}</Text>
              <Text className="text-sm text-foreground-muted">
                {gt(
                  "Threads you name in Settings on desktop or web, and you there, may admit up to {count} machines to your Pen mesh. Each one is a full Pen member and can reach every service on your machines' loopback until you remove it from Pen.",
                  { count: hubSettings.attachDisposableMachines.cap },
                )}{" "}
                {consentText(gt, locale, hubSettings.attachDisposableMachines, now)}
              </Text>
            </View>
            <ThemedSwitch
              accessibilityLabel={gt("Attach disposable machines")}
              value={hubSettings.attachDisposableMachines.enabled}
              disabled={!canConfigure || !hubSettings.enabled || busy !== null}
              onValueChange={(enabled) =>
                void run("disposable-machines", async () => {
                  const result = await updateSettings({
                    environmentId,
                    input: { patch: { hub: { attachDisposableMachines: { enabled } } } },
                  });
                  if (result._tag === "Success")
                    setError(
                      disposableSwitchSaveError(
                        enabled,
                        result.value.hub.attachDisposableMachines.enabled,
                      ) === null
                        ? null
                        : gt(
                            "The hub kept this switch off: the hub was turned off, or its GOAT predates disposable machines. If the hub is on, update GOAT there.",
                          ),
                    );
                  return result;
                })
              }
            />
          </View>
          {machines.error && <Text>{machines.error}</Text>}
          {machines.data?.machines.map((machine) => (
            <View key={machine.attachId}>
              <Text>
                {machine.name} · {machine.message}
              </Text>
              <Text>
                {machine.provisioner.kind === "person"
                  ? gt("Person")
                  : gt("Thread {threadId}", { threadId: machine.provisioner.threadId })}
                {machine.penMember ? ` · ${gt("Still in Pen")}` : ""}
              </Text>
            </View>
          ))}
          <Button label={gt("Refresh machines")} onPress={machines.refresh} />
        </View>
      )}
      {isGoatConnectEnabled() && hubSettings !== null && (
        <View className="flex-row items-center gap-3 rounded-xl bg-grouped-card p-4">
          <View className="flex-1 gap-1">
            <Text className="text-foreground">
              {gt("Allow GOAT Connect devices to reach hub devices")}
            </Text>
            <Text className="text-sm text-foreground-muted">
              {gt(
                "Standing consent for every trusted device on the linked account. After enabling, sign out of GOAT Connect and sign back in. Turning this off ends privileged Connect sessions, including direct hub access. The preference stays saved while the hub is off.",
              )}
            </Text>
          </View>
          <ThemedSwitch
            accessibilityLabel={gt("Allow GOAT Connect devices to reach hub devices")}
            value={hubSettings.connectDevicesHubProxy}
            disabled={!canConfigure || !hubSettings.enabled || busy !== null}
            onValueChange={(connectDevicesHubProxy) =>
              void run("connect-access", async () => {
                const result = await updateSettings({
                  environmentId,
                  input: { patch: { hub: { connectDevicesHubProxy } } },
                });
                if (result._tag === "Success")
                  setError(
                    connectHubProxySaveError(
                      connectDevicesHubProxy,
                      result.value.hub.connectDevicesHubProxy,
                    ) === null
                      ? null
                      : gt(
                          "Update GOAT on the hub to allow GOAT Connect devices to reach hub devices.",
                        ),
                  );
                return result;
              })
            }
          />
        </View>
      )}
      {unsupported ? (
        <Text className="text-sm text-foreground-muted">
          {gt(
            "This hub runs an older GOAT without a device list. Update GOAT on the hub to manage its devices here.",
          )}
        </Text>
      ) : (
        <Button
          label={busy === "check-all" ? gt("Checking…") : gt("Check all")}
          disabled={!canCheck || busy !== null || listed.data === null}
          onPress={() => {
            // Checking reaches each machine, so read its OpenCodex link again too.
            status.refresh();
            void run("check-all", () => check({ environmentId, input: {} }));
          }}
        />
      )}
      {error || (listed.error && !unsupported) ? (
        <Text accessibilityRole="alert" className="text-sm text-danger-foreground">
          {error ?? listed.error}
        </Text>
      ) : null}
      {relayWarning === null ? null : (
        <Text accessibilityRole="alert" className="text-sm text-warning-foreground">
          {relayWarning}
        </Text>
      )}
      {status.error ? (
        <View className="gap-2">
          <Text className="text-sm text-foreground-muted">
            {gt("Could not read OpenCodex link state. {error}", { error: status.error })}
          </Text>
          <Button label={gt("Try again")} disabled={status.isPending} onPress={status.refresh} />
        </View>
      ) : null}
      {listed.data?.notices.map((notice) => (
        <View key={notice.id} className="gap-3 rounded-xl bg-grouped-card p-4">
          <Text className="text-sm text-foreground">
            {gt(
              "Saved devices on this desktop couldn't be unlocked, so none were imported. Add your devices here.",
            )}
          </Text>
          <Button
            label={gt("Dismiss")}
            disabled={!canDismiss || busy !== null}
            onPress={() =>
              void run("dismiss", () => dismiss({ environmentId, input: { id: notice.id } }))
            }
          />
        </View>
      ))}
      {rows.length === 0 ? (
        <Text className="text-foreground-muted">
          {listed.data === null && !listed.error
            ? gt("Loading devices…")
            : gt("No devices added yet.")}
        </Text>
      ) : null}
      {rows.map(({ key, label: rowLabel, node, device, childSetup, childOptIn, missingClis }) => {
        const lastSeen = hubNodeLastSeenLabel(node?.lastSeenAt ?? null, now, {
          locale,
          now: () => gt("Last seen just now"),
          ago: (age) => gt("Last seen {age} ago", { age }),
        });
        const link =
          device !== null
            ? {
                "remote-link": gt("Remote Link Child"),
                "hub-client": gt("Hub client"),
                standalone: gt("Standalone"),
              }[device.transport]
            : childSetup?.state === "child"
              ? gt("Linked to OpenCodex")
              : linkKnown
                ? gt("Not linked to OpenCodex")
                : null;
        return (
          <View key={key} className="gap-2 rounded-xl bg-grouped-card p-4">
            <Text className="font-goat-medium text-foreground">{rowLabel}</Text>
            {link === null ? null : <Text className="text-sm text-foreground-muted">{link}</Text>}
            {node === null ? null : (
              <>
                <Text className="text-sm text-foreground-muted">
                  {node.routes
                    .map((route) =>
                      route.target.kind === "cloud"
                        ? gt("Cloud {name}", { name: route.target.alias })
                        : hubNodeRouteLabel(route),
                    )
                    .join(" · ")}
                </Text>
                <View className="flex-row items-center gap-2">
                  <View
                    accessible={false}
                    className={
                      node.status === "online"
                        ? "size-2 rounded-full bg-primary"
                        : node.status === "offline"
                          ? "size-2 rounded-full bg-danger"
                          : "size-2 rounded-full bg-subtle-strong"
                    }
                  />
                  <Text className="text-sm text-foreground-muted">
                    {node.status === "online"
                      ? gt("Online")
                      : node.status === "offline"
                        ? gt("Offline")
                        : gt("Not checked")}
                    {lastSeen ? ` · ${lastSeen}` : ""}
                  </Text>
                </View>
                <HubNodeClass node={node} now={now} />
              </>
            )}
            {device === null ? null : (
              <Text className="text-sm text-foreground-muted">
                {hubDeviceFacts(device, deviceText).join(" · ")}
              </Text>
            )}
            {missingClis === null ? null : (
              <Text className="text-sm text-warning-foreground">
                {gt(
                  "Missing command-line tools: {names}. Install them from the hub’s connection settings under Providers on your machines.",
                  { names: missingClis.join(", ") },
                )}
              </Text>
            )}
            {childSetup === null ? null : (
              <HubChildSetup
                environmentId={environmentId}
                setup={childSetup}
                onRefresh={status.refresh}
              />
            )}
            {childOptIn === null ? null : (
              <View className="flex-row items-center gap-3">
                <View className="flex-1 gap-1">
                  <Text className="text-sm text-foreground">
                    {gt("Join as OpenCodex Child after each SSH setup")}
                  </Text>
                  <Text className="text-sm text-foreground-muted">
                    {gt(
                      "GOAT installs OpenCodex and Codex there and verifies one request through Home. Turning this off keeps an existing link.",
                    )}
                  </Text>
                </View>
                <ThemedSwitch
                  accessibilityLabel={gt("Join {device} as OpenCodex Child after each SSH setup", {
                    device: rowLabel,
                  })}
                  value={childOptIn.enabled}
                  disabled={!canOptIn || busy !== null}
                  onValueChange={(enabled) =>
                    void run(`opt-in:${childOptIn.host}`, async () => {
                      const result = await setOptIn({
                        environmentId,
                        input: { deviceAlias: childOptIn.host, enabled },
                      });
                      status.refresh();
                      return result;
                    })
                  }
                />
              </View>
            )}
            {node === null ? null : (
              <View className="flex-row flex-wrap gap-2">
                <Button
                  label={busy === node.nodeId ? gt("Checking…") : gt("Check")}
                  accessibilityLabel={gt("Check {device}", { device: node.label })}
                  disabled={!canCheck || busy !== null}
                  onPress={() =>
                    void run(node.nodeId, () =>
                      check({ environmentId, input: { nodeId: node.nodeId } }),
                    )
                  }
                />
                {canRemove && canRemoveHubNode(node) ? (
                  <Button
                    label={gt("Remove")}
                    accessibilityLabel={gt("Remove {device}", { device: node.label })}
                    tone="danger"
                    disabled={busy !== null}
                    onPress={() =>
                      void run(`remove:${node.nodeId}`, () =>
                        remove({ environmentId, input: hubNodeRemovalInput(node) }),
                      )
                    }
                  />
                ) : null}
              </View>
            )}
            {node !== null && !canRemoveHubNode(node) ? (
              <Text className="text-sm text-foreground-muted">
                {gt("Manage cloud machines from the hub's Settings on desktop or web.")}
              </Text>
            ) : null}
          </View>
        );
      })}
    </View>
  );
}
