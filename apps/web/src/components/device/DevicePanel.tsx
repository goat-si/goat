// Adapted from v1 apps/web/src/components/device/DevicePanel.tsx @ 916b5ccc1b2:
// Supports iOS simulators, Android emulators, and physical iOS/Android devices,
// adds a safe 2-step Erase simulator action for iOS simulators only (never creating
// simulators), and keeps devices docked (GOAT 2 has no mini player).
import { useWebT } from "~/device/webI18n";
import { DeviceHostUpdates } from "./DeviceHostUpdates";
import type {
  DevicePlatform,
  DeviceSummary,
  ScopedThreadRef,
} from "@goat2/contracts";
import {
  ArrowUpRightIcon as ArrowUpRight,
  CircleAlertIcon as CircleAlert,
  PlayIcon as Play,
  SmartphoneIcon as Smartphone,
  SquareIcon as Square,
  TrashIcon as Trash,
  XIcon as X,
} from "~/components/solar";
import { type ReactNode, useState } from "react";
import { useNavigate } from "~/npm-shims/tanstack-react-router.tsx";
import type { RightPanelSurface } from "~/rightPanelStore";
import { Button } from "~/components/ui/button";
import { DiscoveryList } from "~/components/ui/discovery-list";
import { Dialog } from "~/components/ui/dialog";
import { WizardPopup } from "~/components/ui/wizard";
import { Spinner } from "~/components/ui/spinner";
import { toastManager } from "~/components/ui/toast";
import { Tooltip, TooltipPopup, TooltipTrigger } from "~/components/ui/tooltip";
import { cn } from "~/lib/utils";
import { readDevicePhysicalMeta } from "~/state/device";
import { deviceErrorText, formatDeviceError } from "~/device/deviceErrorText";
import { DeviceLoadingView } from "./DeviceLoadingView";
import { DEVICE_MODEL_SOURCES_URL } from "./deviceModels";
import { DeviceOwnership } from "./DeviceOwnership";
import { DeviceSetup } from "./DeviceSetup";
import { DeviceWorkspace } from "./DeviceWorkspace";
import { PreviewPanelShell, type PreviewPanelMode } from "../preview/PreviewPanelShell";
import { DeviceAgentAccessBar, DeviceRuntimeAuthBanner } from "~/device/DevicePanelBanners";
import { deviceKey, useDevicePanelController } from "~/device/useDevicePanelController";
import "../../i18n/groups/surfaceView.ts";

const platformLabelKey = (platform: DevicePlatform, devices: readonly DeviceSummary[]) =>
  platform === "ios"
    ? devices.some((device) => device.physical) ? "deviceUi.iosDevices" : "deviceUi.iosSimulators"
    : devices.some((device) => device.physical)
      ? "deviceUi.androidDevices"
      : "deviceUi.androidEmulators";

export function DevicePanel(props: {
  readonly mode: PreviewPanelMode;
  readonly threadRef: ScopedThreadRef;
  readonly surface: Extract<RightPanelSurface, { kind: "device" }>;
  readonly visible: boolean;
  readonly onDismissSetup: () => void;
}) {
  const t = useWebT();
  const navigate = useNavigate();
  const {
    environmentId, threadId, state, loaded, refreshState, list, close, disconnect, controlMode,
    pause, resume, resumeAndroid, androidControlMode, resumeDevice, canConfigure,
    configuringAgentAccess, threadProjectId, projectOverride, effectiveAgentAccess,
    activeProjectGrantIds, pendingDevice, pendingDeviceKey, operationError, setOperation,
    physicalPending, runPhysicalAction, confirmEraseKey, setConfirmEraseKey, stopError,
    setStopError, isStopping, isErasing, hostDisabled, sessions, activeSession, activeDevice,
    waitAuthDevice, waitAuthMeta, waitAuthKey, waitAuthReason, grouped, stoppable, selectDevice,
    stopDevices, toggleAgentAccess, revokeAllProjectGrants, eraseDevice, closeSurface, closeActive,
    removeFromThread, bootingDevices, hostReady, hostBusy, loading, loadError, diagnostics,
  } = useDevicePanelController(props);

  if (loaded && (hostDisabled || (!state.onboardingCompleted && !state.devices.some((device) => device.physical) && sessions.length === 0))) {
    return (
      <Dialog
        open={props.visible}
        onOpenChange={(isOpen) => {
          if (!isOpen) props.onDismissSetup();
        }}
      >
        <WizardPopup>
          <DeviceSetup environmentId={environmentId} state={state} />
        </WizardPopup>
      </Dialog>
    );
  }

  return (
    <PreviewPanelShell mode="embedded">
      <div
        className="relative flex min-h-0 flex-1 flex-col [html:lang(ko)_&]:break-keep"
        data-model-sources={DEVICE_MODEL_SOURCES_URL}
      >
        <div
          className={cn(
            "shrink-0 bg-background",
            loading && "absolute inset-x-0 top-0 z-10 max-h-[40%] overflow-y-auto",
          )}
        >
          <div hidden={!!activeDevice}>
            {diagnostics.map((diagnostic) => (
              <DeviceDiscoveryWarning
                key={`${environmentId}\u0000${diagnostic.hostId}\u0000${diagnostic.detail}`}
                label={diagnostic.label}
                detail={diagnostic.detail}
                incomplete={diagnostic.incomplete}
              />
            ))}
          </div>
          <DeviceHostUpdates state={state} environmentId={environmentId} />
          {bootingDevices.length > 0 ? (
            <div role="status" className="border-b px-3 py-2 text-xs text-muted-foreground">
              {t("surfaceView.startingDevices", { names: bootingDevices.map((device) => device.name).join(", ") })}
            </div>
          ) : null}
          {operationError ? (
            <DeviceNotice tone="error" onDismiss={() => setOperation(null)}>
              {operationError}
            </DeviceNotice>
          ) : null}
          {stopError !== undefined ? (
            <DeviceNotice tone="error" onDismiss={() => setStopError(undefined)}>
              {stopError}
            </DeviceNotice>
          ) : null}
          {waitAuthDevice && waitAuthMeta && waitAuthReason !== undefined && waitAuthKey ? (
            <DeviceRuntimeAuthBanner
              key={waitAuthKey}
              environmentId={environmentId}
              threadId={threadId}
              device={waitAuthDevice}
              transport={waitAuthMeta.transport}
              reason={waitAuthReason}
              canConfigure={canConfigure}
              onList={() => list({ environmentId, input: {} })}
              onResumeIos={() => resume({ environmentId, input: { udid: waitAuthDevice.id } })}
              onPauseIos={() => pause({ environmentId, input: { udid: waitAuthDevice.id } })}
              onCloseSession={() =>
                close({
                  environmentId,
                  input: { threadId, hostId: waitAuthDevice.hostId, deviceId: waitAuthDevice.id, shutdown: false },
                })
              }
              onClosed={closeSurface}
            />
          ) : null}
          {loaded && !activeDevice ? (
            <DeviceAgentAccessBar
              threadProjectId={threadProjectId}
              projectOverride={projectOverride}
              effectiveAgentAccess={effectiveAgentAccess}
              activeProjectGrantCount={activeProjectGrantIds.length}
              canConfigure={canConfigure}
              configuringAgentAccess={configuringAgentAccess}
              onOpenSettings={() => void navigate({ to: "/settings/devices" })}
              onRevokeAllGrants={() => void revokeAllProjectGrants()}
              onToggleAgentAccess={(checked) => void toggleAgentAccess(checked)}
            />
          ) : null}
        </div>
        <div className="@container relative flex min-h-0 flex-1">
          {activeDevice && activeSession ? (
            <DeviceWorkspace
              key={`${environmentId}\u0000${deviceKey(activeDevice)}`}
              environmentId={environmentId}
              threadId={threadId}
              device={activeDevice}
              hostKind={state.hosts.find((host) => host.id === activeDevice.hostId)?.kind}
              hostLabel={
                state.hosts.find((host) => host.id === activeDevice.hostId)?.label ?? t("rightPanel.deviceHost")
              }
              hostDiagnostics={diagnostics.find(({ hostId }) => hostId === activeDevice.hostId)?.detail}
              visible={props.visible}
              onOpenSettings={() => void navigate({ to: "/settings/devices" })}
              onClose={() => closeActive(false)}
              onRemoveFromThread={removeFromThread}
              onPowerOff={() => closeActive(true)}
            />
          ) : loading ? (
            <DeviceLoadingView
              name={pendingDevice?.name ?? t("surfaceView.devices")}
              description={
                pendingDevice
                  ? `${state.hosts.find((host) => host.id === pendingDevice.hostId)?.label ?? t("rightPanel.deviceHost")} · ${pendingDevice.version}`
                  : ""
              }
              stage="opening"
              message={
                (loadError === null ? null : deviceErrorText(loadError, t)) ??
                (pendingDevice
                  ? pendingDevice.booted
                    ? t("surfaceView.openingDevice")
                    : t("surfaceView.startingDevice")
                  : state.hostStatus === "installing"
                    ? t("settings.deviceSettings.checking")
                    : t("surfaceView.findingDevices"))
              }
              error={loadError !== null}
            >
              {loadError !== null ? (
                <Button size="sm" variant="outline" onClick={refreshState}>
                  {t("pulls.retry")}
                </Button>
              ) : null}
            </DeviceLoadingView>
          ) : (
            <div className="scrollbar-gutter-both flex size-full flex-col overflow-y-auto px-5 py-8 text-sm text-muted-foreground">
              <div
                className={cn(
                  "mx-auto flex w-full max-w-xl flex-col gap-6",
                  grouped.length === 0 && "my-auto items-center text-center",
                )}
              >
                {grouped.length === 0 ? (
                  <>
                    <Smartphone className="size-6 opacity-60" />
                    <p
                      className="max-h-32 w-full max-w-sm overflow-y-auto whitespace-pre-line break-words"
                      tabIndex={state.hostStatus === "failed" ? 0 : undefined}
                    >
                      {state.hostStatus === "failed"
                        ? state.hostStatusDetail?.trim() || t("settings.deviceSettings.attention")
                        : t("surfaceView.noDevices")}
                    </p>
                  </>
                ) : null}
                {hostReady && grouped.length > 0 ? (
                  <div className="w-full space-y-6 text-left">
                    {grouped.map((group) => (
                      <section key={group.platform} className="space-y-3">
                        <div className="flex items-center gap-2 text-sm text-muted-foreground">
                          <Smartphone className="size-4 shrink-0" />
                          <h3 className="font-medium">
                            {t(platformLabelKey(group.platform, group.devices))}
                          </h3>
                        </div>
                        <DiscoveryList>
                          {group.devices.map((device) => {
                            const key = deviceKey(device);
                            const meta = readDevicePhysicalMeta(device);
                            const busyRow =
                              isStopping(device) || isErasing(device) || pendingDeviceKey === key;
                            const confirmingErase = confirmEraseKey === key;
                            return (
                              <div key={key} className="flex flex-wrap items-center gap-3 px-3 py-3">
                                <span className="grid size-8 shrink-0 place-items-center rounded-md border border-border/60">
                                  <Smartphone className="size-4" />
                                </span>
                                <div className="flex min-w-0 flex-1 basis-[calc(100%-3rem)] flex-col @[440px]:basis-auto">
                                  <span className="truncate text-sm font-medium text-foreground">
                                    {device.name}
                                  </span>
                                  <span className="truncate text-xs text-muted-foreground">
                                    {`${state.hosts.find((host) => host.id === device.hostId)?.label ?? t("fleet.sidebar.thisMachine")} · ${device.version} · ${t(device.booted ? "deviceUi.running" : "deviceUi.stopped")}`}
                                  </span>
                                  {device.physical ? <span className="inline-flex self-start items-center gap-1 rounded-full border px-2 py-0.5 text-xs">{t("deviceUi.physical")}{meta.transport ? ` · ${meta.transport === "usb" ? "USB" : "Wi-Fi"}` : ""}{meta.paused === true ? ` · ${t("settings.deviceSettings.devicePaused")}` : ""}</span> : meta.paused === true ? <span className="inline-flex self-start items-center gap-1 rounded-full border px-2 py-0.5 text-xs">{t("settings.deviceSettings.devicePaused")}</span> : null}
                                  <DeviceOwnership
                                    environmentId={environmentId}
                                    threadId={threadId}
                                    state={state}
                                    device={device}
                                  />
                                </div>
                                {confirmingErase ? (
                                  <div className="flex items-center gap-1.5">
                                    <Button
                                      variant="destructive-outline"
                                      size="sm"
                                      disabled={busyRow}
                                      aria-label={t("surfaceView.confirmErase", { name: device.name })}
                                      onClick={() => void eraseDevice(device)}
                                    >
                                      {t("surfaceView.erase")}
                                    </Button>
                                    <Button
                                      variant="ghost"
                                      size="sm"
                                      onClick={() => setConfirmEraseKey(null)}
                                    >
                                      {t("desktop.cancel")}
                                    </Button>
                                  </div>
                                ) : (
                                  <>
                                    {!device.physical && meta.paused === true ? (
                                      <Button
                                        variant="outline"
                                        size="sm"
                                        disabled={!canConfigure || busyRow || physicalPending.has(key)}
                                        onClick={() =>
                                          void runPhysicalAction(device, async () => {
                                            const result = await resumeDevice({
                                              environmentId,
                                              input: { deviceId: device.id, hostId: device.hostId },
                                            });
                                            if (result._tag === "Failure") {
                                              toastManager.add({
                                                type: "error",
                                                title: t("deviceUi.resumeFailed", { device: device.name }),
                                                description: formatDeviceError(result.cause),
                                              });
                                            }
                                          })
                                        }
                                      >
                                        {t("deviceUi.resume")}
                                      </Button>
                                    ) : null}
                                    {device.physical && device.platform === "android" && meta.paused === true ? (
                                      <Button
                                        variant="outline"
                                        size="sm"
                                        disabled={!canConfigure || busyRow || physicalPending.has(key)}
                                        onClick={() =>
                                          void runPhysicalAction(device, async () => {
                                            const result = await resumeAndroid({
                                              environmentId,
                                              input: { serial: device.id, hostId: device.hostId },
                                            });
                                            if (result._tag === "Failure") {
                                              toastManager.add({
                                                type: "error",
                                                title: t("deviceUi.resumeFailed", { device: device.name }),
                                                description: formatDeviceError(result.cause),
                                              });
                                            }
                                          })
                                        }
                                      >
                                        {t("deviceUi.resume")}
                                      </Button>
                                    ) : null}
                                    {meta.wirelessAdb ? (
                                      <Button variant="outline" size="sm" disabled={!canConfigure || busyRow || physicalPending.has(key)} onClick={() => void runPhysicalAction(device, async () => { const result = await disconnect({ environmentId, input: { address: device.id } }); if (result._tag === "Failure") setStopError(formatDeviceError(result.cause)); })}>{t("deviceUi.disconnect")}</Button>
                                    ) : null}
                                    {device.physical && device.platform === "ios" && meta.allowControl !== null ? (
                                      <Button
                                        variant="outline"
                                        size="sm"
                                        disabled={!canConfigure || busyRow || physicalPending.has(key)}
                                        onClick={() =>
                                          void runPhysicalAction(device, async () => {
                                            const result = await controlMode({
                                              environmentId,
                                              input: { udid: device.id, allowControl: !meta.allowControl },
                                            });
                                            if (result._tag === "Failure") setStopError(formatDeviceError(result.cause));
                                          })
                                        }
                                      >
                                        {t(meta.allowControl ? "deviceUi.controlOn" : "deviceUi.controlOff")}
                                      </Button>
                                    ) : null}
                                    {device.physical && device.platform === "android" && meta.allowControl !== null ? (
                                      <Button
                                        variant="outline"
                                        size="sm"
                                        disabled={!canConfigure || busyRow || physicalPending.has(key)}
                                        onClick={() =>
                                          void runPhysicalAction(device, async () => {
                                            const result = await androidControlMode({
                                              environmentId,
                                              input: { serial: device.id, allowControl: !meta.allowControl, hostId: device.hostId },
                                            });
                                            if (result._tag === "Failure") setStopError(formatDeviceError(result.cause));
                                          })
                                        }
                                      >
                                        {t(meta.allowControl ? "deviceUi.controlOn" : "deviceUi.controlOff")}
                                      </Button>
                                    ) : null}
                                    {device.physical && device.platform === "ios" ? (
                                      meta.paused === null ? (
                                        <span className="inline-flex items-center rounded-full border px-2 py-0.5 text-xs text-muted-foreground">
                                          {t("deviceUi.unknownControl")}
                                        </span>
                                      ) : (
                                        <Tooltip>
                                          <TooltipTrigger
                                            render={
                                              <Button
                                                variant="outline"
                                                size="sm"
                                                disabled={!canConfigure || busyRow || physicalPending.has(key)}
                                                onClick={() =>
                                                  void runPhysicalAction(device, async () => {
                                                    const result = await (meta.paused ? resume : pause)({
                                                      environmentId,
                                                      input: { udid: device.id },
                                                    });
                                                    if (result._tag === "Failure") setStopError(formatDeviceError(result.cause));
                                                  })
                                                }
                                              />
                                            }
                                          >
                                            {t(meta.paused ? "deviceUi.resume" : "deviceUi.pause")}
                                          </TooltipTrigger>
                                          <TooltipPopup>
                                            {t("deviceUi.pauseHint")}
                                          </TooltipPopup>
                                        </Tooltip>
                                      )
                                    ) : null}
                                    {!device.physical && device.platform === "ios" ? (
                                      <Tooltip>
                                        <TooltipTrigger
                                          render={
                                            <Button
                                              variant="outline"
                                              size="icon-sm"
                                              disabled={busyRow}
                                              aria-label={t("surfaceView.eraseNamed", { name: device.name })}
                                              onClick={() => setConfirmEraseKey(key)}
                                            />
                                          }
                                        >
                                          {isErasing(device) ? <Spinner size="xs" /> : <Trash />}
                                        </TooltipTrigger>
                                        <TooltipPopup>{t("surfaceView.eraseSimulator")}</TooltipPopup>
                                      </Tooltip>
                                    ) : null}
                                    {device.booted && !device.physical ? (
                                      <Tooltip>
                                        <TooltipTrigger
                                          render={
                                            <Button
                                              variant="outline"
                                              size="icon-sm"
                                              disabled={busyRow}
                                              aria-label={t("agents.stopAgent", { name: device.name })}
                                              onClick={() => void stopDevices([device])}
                                            />
                                          }
                                        >
                                          {isStopping(device) ? <Spinner size="xs" /> : <Square />}
                                        </TooltipTrigger>
                                        <TooltipPopup>{t("previewSessions.stop")}</TooltipPopup>
                                      </Tooltip>
                                    ) : null}
                                    <Button
                                      variant="outline"
                                      size="sm"
                                      disabled={
                                        pendingDeviceKey !== null ||
                                        isStopping(device) ||
                                        isErasing(device)
                                      }
                                      aria-label={t(device.booted ? "surfaceView.openNamed" : "surfaceView.startNamed", { name: device.name })}
                                      onClick={() => void selectDevice(key)}
                                    >
                                      {pendingDeviceKey === key ? (
                                        <Spinner size="xs" />
                                      ) : device.booted ? (
                                        <ArrowUpRight />
                                      ) : (
                                        <Play />
                                      )}
                                      {t(device.booted ? "deviceUi.open" : "deviceUi.start")}
                                    </Button>
                                  </>
                                )}
                              </div>
                            );
                          })}
                        </DiscoveryList>
                      </section>
                    ))}
                  </div>
                ) : null}
                {loaded && !hostBusy ? (
                  <div
                    className={cn(
                      "flex flex-wrap gap-2",
                      grouped.length > 0 ? "self-start" : "self-center",
                    )}
                  >
                    <Button
                      variant="outline"
                      size="sm"
                      onClick={() => void list({ environmentId, input: {} })}
                    >
                      {t("deviceUi.refreshDevices")}
                    </Button>
                    {state.hostStatus !== "failed" && stoppable.length > 0 ? (
                      <Button
                        variant="outline"
                        size="sm"
                        disabled={stoppable.every(isStopping)}
                        onClick={() =>
                          void stopDevices(stoppable.filter((device) => !isStopping(device)))
                        }
                      >
                        {t("deviceUi.stopAll")}
                      </Button>
                    ) : null}
                  </div>
                ) : null}
              </div>
            </div>
          )}
        </div>
      </div>
    </PreviewPanelShell>
  );
}

function DeviceNotice(props: {
  readonly tone: "warning" | "error";
  readonly onDismiss: () => void;
  readonly children: ReactNode;
}) {
  const t = useWebT();
  return (
    <div
      role="alert"
      className={cn(
        "flex items-start gap-2 border-b px-3 py-2 text-xs",
        props.tone === "warning"
          ? "bg-warning-surface text-warning-foreground"
          : "bg-destructive/5 text-destructive",
      )}
    >
      <CircleAlert className="mt-1 size-3.5 shrink-0" />
      <div
        className="max-h-32 min-w-0 flex-1 overflow-y-auto whitespace-pre-wrap break-words"
        tabIndex={0}
      >
        {props.children}
      </div>
      <Button
        size="icon-xs"
        variant="ghost"
        aria-label={props.tone === "warning" ? t("surfaceView.dismissWarning") : t("surfaceView.dismissError")}
        onClick={props.onDismiss}
      >
        <X />
      </Button>
    </div>
  );
}

function DeviceDiscoveryWarning(props: {
  readonly label: string;
  readonly detail: string;
  readonly incomplete: ReadonlyArray<DevicePlatform>;
}) {
  const [dismissed, setDismissed] = useState(false);
  if (dismissed) return null;
  return (
    <DeviceNotice tone="warning" onDismiss={() => setDismissed(true)}>
      <p className="font-medium">{props.label}</p>
      <p>{props.detail}</p>
      {props.incomplete.length > 0 ? (
        <p>{props.incomplete.map((platform) => platform === "ios" ? "iOS" : "Android").join(", ")}</p>
      ) : null}
    </DeviceNotice>
  );
}
