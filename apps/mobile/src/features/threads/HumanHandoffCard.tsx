import {
  codexRouteErrorMessage,
  handoffExpiryLabel,
  handoffRespondErrorMessage,
} from "@goat2/client-runtime/state/provider-instance-display";
import { computerUseGrantLabel } from "@goat2/client-runtime/computerUseGrant";
import { squashAtomCommandFailure } from "@goat2/client-runtime/state/runtime";
import * as DateTime from "effect/DateTime";
import { useIsFocused, useNavigation } from "@react-navigation/native";
import { CopyTextButton } from "./CopyTextButton";
import { localizeHandoffKind } from "../../components/ui/statusLabels";
import { runWithFinally } from "../../lib/asyncFinally";
import { AsyncResult } from "effect/reactivity";
import * as Option from "effect/Option";
import {
  sshHostPollDelay,
  sshHostProgressComplete,
  sshHostProgressText,
  sshHostProgressRecovery,
} from "@goat2/client-runtime/state/sshHost";
import { RegistryContext, useAtomValue } from "@effect/atom-react";
import {
  AuthProvidersManageScope,
  AuthOrchestrationReadScope,
  AuthSettingsWriteScope,
  COMPUTER_USE_GRANT_HANDOFF_PATH,
  BROWSER_CLAIM_ANSWER_HANDOFF_PATH,
  PREVIEW_HANDOFF_PATH,
  computerUseGrantLiveUntil,
  isHandoffPending,
  isProviderHandoffPath,
  PROVIDER_SETUP_HANDOFF_PATH,
  type EnvironmentId,
  type Handoff,
  type HandoffHuman,
} from "@goat2/contracts";
import { useContext, useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { AppState, Linking, View } from "react-native";
import { AppText as Text } from "../../components/ui/AppText";
import { ProtectedSecretValue } from "../../components/ui/ProtectedSecretValue";
import { useEnvironmentScope } from "../../state/session";
import { serverEnvironment, sshHost } from "../../state/server";
import { useAtomCommand } from "../../state/use-atom-command";
import { Button } from "../../components/ui/Button";
import { type SafeGTFn, useSafeGT } from "../../i18n/safeGT";

function handoffStateLabel(gt: SafeGTFn, state: Handoff["state"]): string {
  switch (state) {
    case "completed":
      return gt("Approved");
    case "declined":
      return gt("Declined");
    case "cancelled":
      return gt("Cancelled");
    case "expired":
      return gt("Expired");
    case "failed":
      return gt("Failed");
    case "pending":
      return gt("Pending");
    case "opened":
      return gt("Opened");
  }
}

type HumanHandoffCardProps = {
  environmentId: EnvironmentId;
  handoff: Handoff;
  inherited: boolean;
  /** The environment that receives the answer is not connected; answering waits for it. */
  offline?: boolean;
};

export function HumanHandoffCard(props: HumanHandoffCardProps) {
  const canOpen = useAtomValue(serverEnvironment.openHandoff.permissionAtom(props.environmentId));
  const canRespond = useAtomValue(
    serverEnvironment.respondHandoff.permissionAtom(props.environmentId),
  );
  const canManageProviders = useEnvironmentScope(
    props.handoff.target.environmentId,
    AuthProvidersManageScope,
  );
  const canWriteSettings = useEnvironmentScope(
    props.handoff.target.environmentId,
    AuthSettingsWriteScope,
  );
  const canTargetPermission = useAtomValue(
    (isProviderHandoffPath(props.handoff.target.path)
      ? serverEnvironment.mutateProviderInstance
      : props.handoff.target.path === "ssh.host_add"
        ? serverEnvironment.trustSshHost
        : serverEnvironment.prepareSshHost
    ).permissionAtom(props.handoff.target.environmentId),
  );
  const canTarget =
    props.handoff.target.path === COMPUTER_USE_GRANT_HANDOFF_PATH
      ? canWriteSettings
      : canTargetPermission &&
        (!isProviderHandoffPath(props.handoff.target.path) || canManageProviders);
  return (
    <HumanHandoffCardContent
      key={`${props.environmentId}:${props.handoff.handoffId}:${canOpen}:${canRespond}:${canTarget}`}
      {...props}
    />
  );
}

function HumanHandoffCardContent(props: HumanHandoffCardProps) {
  const gt = useSafeGT();
  const { handoff } = props;
  const isSsh = handoff.target.path.startsWith("ssh.");
  const isComputerUse = handoff.target.path === COMPUTER_USE_GRANT_HANDOFF_PATH;
  const isBrowserClaim = handoff.target.path === BROWSER_CLAIM_ANSWER_HANDOFF_PATH;
  const isDesktopHandoff =
    !isComputerUse && handoff.computerUseForeground?.target === "desktop";
  const isBrowserHandoff =
    handoff.target.path === PREVIEW_HANDOFF_PATH && !isDesktopHandoff;
  const isAppRequest =
    isComputerUse &&
    handoff.apps !== undefined &&
    handoff.apps.length > 0 &&
    handoff.computerUseForeground === undefined;
  // Computer use grants share the provider cards' host-bound review, labels and gating.
  const isProvider = isProviderHandoffPath(handoff.target.path) || isComputerUse;
  const isProviderHome = handoff.target.path === "provider.home_request";
  const isProviderSetup = handoff.target.path === PROVIDER_SETUP_HANDOFF_PATH;
  const navigation = useNavigation();
  const isKeyAuth = handoff.kind === "terminal" && handoff.target.path === "ssh.host_prepare";
  const canCancel = handoff.target.path !== "ssh.host_add" && !isKeyAuth && !isAppRequest;
  const resolvedLabel = handoffStateLabel(gt, handoff.state);
  const isRuntimeUpdate =
    handoff.kind === "approval" && handoff.target.path === "ssh.runtime_update";
  const canManageProviders = useEnvironmentScope(
    handoff.target.environmentId,
    AuthProvidersManageScope,
  );
  const canWriteSettings = useEnvironmentScope(
    handoff.target.environmentId,
    AuthSettingsWriteScope,
  );
  const canTargetPermission = useAtomValue(
    (isProvider
      ? serverEnvironment.mutateProviderInstance
      : handoff.target.path === "ssh.host_add"
        ? serverEnvironment.trustSshHost
        : serverEnvironment.prepareSshHost
    ).permissionAtom(handoff.target.environmentId),
  );
  const canTarget = isComputerUse
    ? canWriteSettings
    : canTargetPermission && (!isProvider || canManageProviders);
  const liveUntil = useComputerUseGrantLiveUntil(handoff);
  const canOpen = useAtomValue(serverEnvironment.openHandoff.permissionAtom(props.environmentId));
  const allowed = useAtomValue(
    serverEnvironment.respondHandoff.permissionAtom(props.environmentId),
  );
  const open = useAtomCommand(serverEnvironment.openHandoff, {
    label: "open handoff",
    reportFailure: false,
    reportDefect: false,
  });
  const respond = useAtomCommand(serverEnvironment.respondHandoff, {
    label: "respond to handoff",
    reportFailure: false,
    reportDefect: false,
  });
  const refreshProviders = useAtomCommand(serverEnvironment.refreshProviders, {
    reportFailure: false,
    reportDefect: false,
  });
  const canReadProviders = useEnvironmentScope(
    handoff.target.environmentId,
    AuthOrchestrationReadScope,
  );
  const canRefreshPermission = useAtomValue(
    serverEnvironment.refreshProviders.permissionAtom(handoff.target.environmentId),
  );
  const canRefresh = canRefreshPermission && canReadProviders;
  const [routeCheck, setRouteCheck] = useState<string | null>(null);
  const checkProviderRoute = async () => {
    const result = await refreshProviders({
      environmentId: handoff.target.environmentId,
      input: { fresh: true, refreshModels: true },
    });
    if (result._tag === "Failure")
      setRouteCheck(codexRouteErrorMessage(squashAtomCommandFailure(result)));
    else setRouteCheck(null);
  };
  const [human, setHuman] = useState<HandoffHuman | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const inFlight = useRef(false);
  const lifetime = useRef(0);
  useEffect(
    () => () => {
      lifetime.current += 1;
    },
    [],
  );
  const pending = isHandoffPending(handoff.state);
  const offline = props.offline === true;
  const act = async (
    action: "opened" | "completed" | "declined" | "cancelled",
    computerUseScope?: "session" | "always",
  ) => {
    const targetRequired = isProvider && !(isComputerUse && action === "cancelled");
    if (
      inFlight.current ||
      offline ||
      (isBrowserClaim && action === "completed" && !canWriteSettings) ||
      (targetRequired && !canTarget) ||
      (isProvider && !(action === "opened" ? canOpen : allowed))
    )
      return;
    inFlight.current = true;
    const generation = lifetime.current;
    setBusy(true);
    setError(null);
    const input = { threadId: handoff.requestedBy.threadId, handoffId: handoff.handoffId };
    await runWithFinally(
      async () => {
        if (action === "opened") {
          const result = await open({ environmentId: props.environmentId, input });
          if (generation !== lifetime.current) return;
          if (result._tag === "Success") setHuman(result.value.human);
          else setError(gt("Could not open this handoff. Check its status and your permissions."));
        } else {
          const result = await respond({
            environmentId: props.environmentId,
            input: {
              ...input,
              action,
              ...(computerUseScope === undefined ? {} : { computerUseScope }),
            },
          });
          if (generation !== lifetime.current) return;
          if (result._tag === "Success") {
            setHuman(null);
            if (isProviderHome && action === "completed" && canRefresh) await checkProviderRoute();
          } else
            setError(
              isProviderHome
                ? codexRouteErrorMessage(squashAtomCommandFailure(result))
                : handoffRespondErrorMessage(squashAtomCommandFailure(result)),
            );
        }
      },
      () => {
        inFlight.current = false;
        setBusy(false);
      },
    );
  };
  const openProviderSetup = () => {
    if (human === null) return;
    const setup = human.providerSetup;
    navigation.navigate("SettingsProviderAccounts", {
      environmentId: handoff.target.environmentId,
      ...(setup?.driver ? { driver: setup.driver } : {}),
      ...(setup?.instanceId ? { instanceId: setup.instanceId } : {}),
    });
  };
  return (
    <View className="mb-3 gap-3 rounded-[20px] border border-border bg-card-alt p-4">
      <Text className="font-goat-bold text-base text-foreground">{handoff.title}</Text>
      <Text className="font-sans text-sm text-foreground-muted">{handoff.reason}</Text>
      {isSsh || isProvider ? (
        pending && handoff.expiresAt ? (
          <Text className="font-sans text-xs text-foreground-muted">
            {handoffExpiryLabel(handoff.expiresAt)}
          </Text>
        ) : null
      ) : isDesktopHandoff ? (
        <Text testID="handoff-target-meta" className="font-sans text-xs text-foreground-muted">
          {gt("Desktop · {state}", { state: handoffStateLabel(gt, handoff.state) })}
        </Text>
      ) : isBrowserHandoff ? (
        <Text testID="handoff-target-meta" className="font-sans text-xs text-foreground-muted">
          {gt("Browser · {state}", { state: handoffStateLabel(gt, handoff.state) })}
        </Text>
      ) : (
        <Text className="font-sans text-xs text-foreground-muted">
          {localizeHandoffKind(handoff.kind, gt)} · {handoffStateLabel(gt, handoff.state)}
        </Text>
      )}
      {!pending ? (
        isComputerUse ? (
          <View className="gap-2">
            <Text className="font-sans text-sm text-foreground-muted">
              {computerUseGrantLabel(handoff, liveUntil)}
            </Text>
            {liveUntil !== null && !props.inherited ? (
              <Button
                tone="secondary"
                label={gt("End computer use")}
                disabled={busy || offline || !allowed}
                onPress={() => void act("cancelled")}
              />
            ) : null}
          </View>
        ) : (
          <Text className="font-sans text-sm text-foreground-muted">
            {(isBrowserClaim ? handoff.resultMessage : undefined) ??
              (handoff.resolvedBy
                ? gt("{status} by {user}", {
                    status: resolvedLabel,
                    user: handoff.resolvedBy,
                  })
                : resolvedLabel)}
          </Text>
        )
      ) : props.inherited ? (
        <Text className="font-sans text-sm text-foreground-muted">
          {gt("Review this request in its original thread.")}
        </Text>
      ) : (
        <>
          {offline ? (
            <Text className="font-sans text-sm text-foreground-muted">
              {gt("Reconnect to answer.")}
            </Text>
          ) : null}
          {human === null ? (
            <>
              {isDesktopHandoff ? (
                <Text className="font-sans text-xs text-foreground-muted">
                  {gt("Finish this step on the computer running GOAT, then confirm below.")}
                </Text>
              ) : isBrowserHandoff ? (
                <Text className="font-sans text-xs text-foreground-muted">
                  {gt("Finish this step in the agent's browser tab, then confirm below.")}
                </Text>
              ) : null}
              <Button
                tone="primary"
                label={gt("Review request")}
                disabled={busy || offline || !canOpen || ((isSsh || isProvider) && !canTarget)}
                onPress={() => void act("opened")}
              />
            </>
          ) : (
            <>
              {isProviderSetup ? (
                <Button
                  tone="primary"
                  label={gt("Open setup")}
                  disabled={busy || offline || !allowed || !canTarget}
                  onPress={openProviderSetup}
                />
              ) : null}
              <Text className="font-sans text-sm text-foreground">{human.location}</Text>
              {human.fingerprint ? (
                <>
                  <Text className="font-sans text-sm text-foreground-muted">
                    {gt("If your server provider shows a host key, check that it matches.")}
                  </Text>
                  <Text selectable className="font-mono text-sm text-foreground">
                    {human.fingerprint}
                  </Text>
                </>
              ) : null}
              {human.url ? (
                <Button
                  tone="primary"
                  label={gt("Open sign-in page")}
                  onPress={() =>
                    void Linking.openURL(human.url!).catch(() =>
                      setError(gt("Could not open the sign-in page.")),
                    )
                  }
                />
              ) : null}
              {human.userCode ? (
                <ProtectedSecretValue
                  value={human.userCode}
                  label={gt("Verification code")}
                  allowCopy
                  editable={!busy && !offline}
                />
              ) : null}
              {human.command ? (
                <>
                  <Text className="font-sans text-sm text-foreground-muted">
                    {gt(
                      "Run this in your own terminal on the computer that runs GOAT. If the server asks for a password, enter it there; GOAT never sees it.",
                    )}
                  </Text>
                  <Text selectable className="font-mono text-sm text-foreground">
                    {human.command}
                  </Text>
                </>
              ) : null}
              <Text className="font-sans text-xs text-foreground-muted">
                {gt("Only you see these details. The agent never does.")}
              </Text>
              <Button
                tone="primary"
                label={
                  isAppRequest
                    ? gt("Allow for this conversation")
                    : isRuntimeUpdate
                      ? gt("Update now")
                      : handoff.kind === "approval"
                        ? gt("Approve")
                        : isKeyAuth
                          ? gt("I've added the key")
                          : gt("I've completed this step")
                }
                disabled={
                  busy ||
                  offline ||
                  !allowed ||
                  ((isSsh || isProvider) && !canTarget) ||
                  (isBrowserClaim && !canWriteSettings)
                }
                onPress={() => void act("completed", isAppRequest ? "session" : undefined)}
              />
              {isAppRequest ? (
                <Button
                  tone="primary"
                  label={gt("Always allow {apps}", { apps: handoff.apps?.join(", ") ?? "" })}
                  disabled={busy || offline || !allowed || !canTarget}
                  onPress={() => void act("completed", "always")}
                />
              ) : null}
            </>
          )}
          {!isRuntimeUpdate ? (
            <Button
              tone="primary"
              label={gt("Decline")}
              disabled={busy || offline || !allowed || ((isSsh || isProvider) && !canTarget)}
              onPress={() => void act("declined")}
            />
          ) : null}
          {canCancel ? (
            <Button
              tone="primary"
              label={isRuntimeUpdate ? gt("Cancel") : gt("Cancel request")}
              disabled={
                busy ||
                offline ||
                !allowed ||
                (!isComputerUse && (isSsh || isProvider) && !canTarget)
              }
              onPress={() => void act("cancelled")}
            />
          ) : null}
        </>
      )}
      {isProviderHome && handoff.state === "completed" && !props.inherited ? (
        <View className="gap-2">
          {routeCheck ? (
            <Text accessibilityRole="alert" className="text-sm text-danger-foreground">
              {routeCheck}
            </Text>
          ) : null}
          <Button
            tone="primary"
            label={gt("Check provider status")}
            disabled={busy || offline || !canRefresh}
            onPress={() => void checkProviderRoute()}
          />
        </View>
      ) : null}
      {isSsh && handoff.state === "completed" && !props.inherited ? (
        <SshHandoffProgress environmentId={props.environmentId} handoff={handoff} />
      ) : null}
      {error ? (
        <Text accessibilityRole="alert" className="font-sans text-sm text-danger-foreground">
          {error}
        </Text>
      ) : null}
    </View>
  );
}

function subscribeAppState(listener: () => void) {
  const subscription = AppState.addEventListener("change", listener);
  return () => subscription.remove();
}

function SshHandoffProgress(props: { environmentId: EnvironmentId; handoff: Handoff }) {
  const focused = useIsFocused();
  const appState = useSyncExternalStore(subscribeAppState, () => AppState.currentState);
  return focused && appState === "active" ? <VisibleSshHandoffProgress {...props} /> : null;
}

function VisibleSshHandoffProgress({
  environmentId,
  handoff,
}: {
  environmentId: EnvironmentId;
  handoff: Handoff;
}) {
  const gt = useSafeGT();
  const registry = useContext(RegistryContext);
  const target = useMemo(
    () => ({
      environmentId,
      input: { threadId: handoff.requestedBy.threadId, handoffId: handoff.handoffId },
      targetPath: handoff.target.path,
    }),
    [environmentId, handoff.requestedBy.threadId, handoff.handoffId, handoff.target.path],
  );
  const query = useAtomValue(sshHost.handoffProgress(target));
  const progress = query._tag === "Failure" ? null : Option.getOrNull(AsyncResult.value(query));
  const approvalFresh =
    handoff.state === "completed" &&
    handoff.kind === "approval" &&
    handoff.resolvedAt !== undefined &&
    query._tag === "Success" &&
    query.timestamp - DateTime.toEpochMillis(handoff.resolvedAt) < 10 * 60_000;
  const snapshot = progress?.kind === "available" ? progress.result.status : undefined;
  const awaitingResume =
    snapshot?.setup?.stage === "runtime" &&
    (snapshot.state === "untrusted" ||
      snapshot.state === "trust_pending" ||
      snapshot.state === "stopped");
  const approvalExpired =
    handoff.state === "completed" &&
    ((handoff.kind === "approval" && awaitingResume && !approvalFresh) ||
      (snapshot?.state === "failed" && snapshot.failure?.reason === "approval_expired"));
  const delay =
    progress?.kind === "available" && !approvalExpired
      ? sshHostPollDelay(progress.result, approvalFresh)
      : null;
  useEffect(() => {
    if (handoff.state === "completed" || isHandoffPending(handoff.state))
      sshHost.refreshHandoffProgress(registry, target);
  }, [registry, target, handoff.state]);
  useEffect(() => {
    if (delay === null || query.waiting) return;
    const timer = setTimeout(() => sshHost.refreshHandoffProgress(registry, target), delay);
    return () => clearTimeout(timer);
  }, [registry, target, query, delay]);
  if (progress === null)
    return query._tag === "Failure" ? (
      <Text accessibilityRole="alert">
        {gt("Could not read host progress. Check your connection and permissions.")}
      </Text>
    ) : null;
  const text = approvalExpired
    ? progress.kind === "available" && handoff.target.path === "ssh.runtime_update"
      ? gt("This approval expired before GOAT could update {host}. Ask again.", {
          host: progress.host,
        })
      : progress.kind === "available"
        ? gt("This approval expired before GOAT could set up {host}. Ask the agent again.", {
            host: progress.host,
          })
        : null
    : sshHostProgressText(progress);
  const recovery = approvalExpired ? null : sshHostProgressRecovery(progress);
  const publicKey =
    progress.kind === "available" && progress.result.status?.state === "auth_failed"
      ? (progress.result.status.keyAuth?.publicKey ?? progress.result.status.publicKey)
      : undefined;
  return (
    <View accessibilityLiveRegion="polite" className="gap-1">
      {progress.kind === "available" && handoff.state === "completed" && delay !== null ? (
        <Text>
          {handoff.target.path === "ssh.runtime_update"
            ? gt("Approved · GOAT is updating {host}", { host: progress.host })
            : gt("Approved · GOAT is setting up {host}", { host: progress.host })}
        </Text>
      ) : null}
      {text ? <Text>{text}</Text> : null}
      {recovery ? <Text>{recovery}</Text> : null}
      {publicKey ? (
        <View>
          <Text selectable className="font-mono text-sm text-foreground">
            {publicKey}
          </Text>
          <CopyTextButton accessibilityLabel={gt("Copy public key")} text={publicKey} />
        </View>
      ) : null}
      {progress.kind === "available" ? (
        <Button
          tone="primary"
          label={gt("Refresh host status")}
          disabled={query.waiting}
          onPress={() => sshHost.refreshHandoffProgress(registry, target)}
        />
      ) : null}
      {sshHostProgressComplete(progress) && progress.kind === "available" ? (
        <Text>
          {gt(
            "{host} is ready for agents on this environment. It won't appear as its own environment in the sidebar.",
            { host: progress.host },
          )}
        </Text>
      ) : null}
    </View>
  );
}

/** An approved computer use admission: when it ends, refreshed once when that time passes. */
function useComputerUseGrantLiveUntil(handoff: Handoff): Date | null {
  const [now, setNow] = useState(() => Date.now());
  const until = computerUseGrantLiveUntil(handoff, now) ?? undefined;
  useEffect(() => {
    if (until === undefined) return;
    const timer = setTimeout(() => setNow(Date.now()), Math.max(0, until - Date.now()) + 50);
    return () => clearTimeout(timer);
  }, [until]);
  return until === undefined ? null : new Date(until);
}
