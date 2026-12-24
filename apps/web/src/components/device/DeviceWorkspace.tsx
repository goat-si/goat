import { AuthSettingsWriteScope, type DeviceHostSummary, type DeviceSummary, type EnvironmentId } from "@goat2/contracts";
import { useRef, useState } from "react";
import {
  captureDeviceScreenshot,
  DeviceScreenshotError,
} from "~/features/phone";
import { Button } from "~/components/ui/button";
import { toastManager } from "~/components/ui/toast";
import { useWebT } from "~/device/webI18n";
import {
  deviceEnvironment,
  readDevicePhysicalMeta,
  refreshDeviceHubAccess,
  useDeviceHubAccess,
} from "~/state/device";
import { formatDeviceError } from "~/device/deviceErrorText";
import { useEnvironmentScope } from "~/state/session";
import { useAtomCommand } from "~/state/use-atom-command";
import type { AtomCommandResult } from "~/lib/atomCommands.ts";
import { DeviceControlsRail } from "./DeviceControlsRail";
import { DeviceLiveView } from "~/device/DeviceLiveView";
import { DeviceToolsPanel } from "./DeviceToolsPanel";
import { useDeviceControls } from "./useDeviceControls";
import { useDocumentVisible } from "./useDocumentVisible";
import "../../i18n/groups/surfaceView.ts";

const DOWNLOAD_URL_LIFETIME_MS = 60_000;

type PhysicalControlAction =
  | "pause"
  | "resume"
  | "androidResume"
  | "androidEnable"
  | "androidDisable"
  | "deviceResume"
  | "takeover"
  | "enable"
  | "disconnect";

function physicalIosScreenshotUrl(httpBase: string, wsTicket: string | undefined, deviceId: string): string {
  let origin: string;
  try {
    origin = new URL(httpBase).origin;
  } catch {
    origin = httpBase.replace(/\/api\/device-hub\/?$/u, "").replace(/\/+$/u, "");
  }
  const query = wsTicket ? `?wsTicket=${encodeURIComponent(wsTicket)}` : "";
  return `${origin}/api/device/physical-ios/${encodeURIComponent(deviceId)}/screenshot${query}`;
}

// React Compiler cannot compile a component holding try/finally, so the pending flag is cleared in this module function.
async function runPhysicalControlRequest(
  action: PhysicalControlAction,
  request: () => Promise<AtomCommandResult<unknown, unknown>>,
  onResult: (result: AtomCommandResult<unknown, unknown>) => void,
  setPhysicalPending: (action: PhysicalControlAction | null) => void,
  setPhysicalError: (error: string | null) => void,
): Promise<void> {
  setPhysicalPending(action);
  setPhysicalError(null);
  try {
    onResult(await request());
  } finally {
    setPhysicalPending(null);
  }
}

export function DeviceWorkspace(props: {
  environmentId: EnvironmentId;
  threadId?: string | undefined;
  device: DeviceSummary;
  hostLabel: string;
  hostKind: DeviceHostSummary["kind"] | undefined;
  hostDiagnostics: string | undefined;
  visible: boolean;
  onClose: () => void;
  onRemoveFromThread?: (() => void) | undefined;
  onPowerOff: () => void;
  onOpenSettings?: () => void;
}) {
  const t = useWebT();
  const [toolsOpen, setToolsOpen] = useState(false);
  const [axOverlay, setAxOverlay] = useState(false);
  const [screenshotPending, setScreenshotPending] = useState(false);
  const [screenshotError, setScreenshotError] = useState<string | null>(null);
  const [physicalPending, setPhysicalPending] = useState<PhysicalControlAction | null>(null);
  const [physicalError, setPhysicalError] = useState<string | null>(null);
  // A capture always finishes, even if the panel hides or closes meanwhile; the user asked for it.
  const capturing = useRef(false);
  const access = useDeviceHubAccess(props.environmentId, props.device.hostId);
  const canConfigure = useEnvironmentScope(props.environmentId, AuthSettingsWriteScope);
  const pausePhysical = useAtomCommand(deviceEnvironment.physicalPause, { reportFailure: false });
  const disconnect = useAtomCommand(deviceEnvironment.adbDisconnect, { reportFailure: false });
  const resumePhysical = useAtomCommand(deviceEnvironment.physicalResume, { reportFailure: false });
  const resumeAndroid = useAtomCommand(deviceEnvironment.androidResume, { reportFailure: false });
  const controlModeAndroid = useAtomCommand(deviceEnvironment.androidControlMode, { reportFailure: false });
  const resumeDevice = useAtomCommand(deviceEnvironment.resume, { reportFailure: false });
  const controlModePhysical = useAtomCommand(deviceEnvironment.physicalControlMode, {
    reportFailure: false,
  });
  const documentVisible = useDocumentVisible();
  const activeVisible = props.visible && documentVisible;
  const deviceMeta = readDevicePhysicalMeta(props.device);
  const physicalMeta = props.device.physical ? deviceMeta : null;
  const isPhysicalIos = props.device.physical === true && props.device.platform === "ios";
  // Physical iOS devices use CoreDevice endpoints rather than simulator host detail/action RPCs.
  const runsHostCommands = !props.device.physical && (props.hostKind === "local" || props.hostKind === "ssh");
  const controls = useDeviceControls({
    ...props,
    access,
    visible: activeVisible && runsHostCommands,
  });
  const hostControlsError = runsHostCommands ? controls.error : null;
  const runPhysicalControl = async (action: PhysicalControlAction) => {
    if (!canConfigure || physicalPending !== null) return;
    await runPhysicalControlRequest(
      action,
      () =>
        action === "disconnect"
          ? disconnect({ environmentId: props.environmentId, input: { address: props.device.id } })
          : action === "androidResume"
          ? resumeAndroid({ environmentId: props.environmentId, input: { serial: props.device.id, hostId: props.device.hostId } })
          : action === "androidEnable" || action === "androidDisable"
          ? controlModeAndroid({
              environmentId: props.environmentId,
              input: { serial: props.device.id, allowControl: action === "androidEnable", hostId: props.device.hostId },
            })
          : action === "deviceResume"
          ? resumeDevice({ environmentId: props.environmentId, input: { deviceId: props.device.id, hostId: props.device.hostId } })
          : action === "pause"
          ? pausePhysical({ environmentId: props.environmentId, input: { udid: props.device.id } })
          : action === "resume"
            ? resumePhysical({ environmentId: props.environmentId, input: { udid: props.device.id } })
            : controlModePhysical({
                environmentId: props.environmentId,
                input: { udid: props.device.id, allowControl: action === "enable" },
              }),
      (result) => {
        if (result._tag === "Failure") {
          const message = formatDeviceError(result.cause);
          if (action === "androidResume" || action === "deviceResume") {
            toastManager.add({ type: "error", title: t("deviceUi.resumeFailed", { device: props.device.name }), description: message });
          }
          if (action !== "androidResume") {
            setPhysicalError(message);
          }
        }
      },
      setPhysicalPending,
      setPhysicalError,
    );
  };
  const saveScreenshot = () => {
    if (!access || capturing.current || !props.visible) return;
    capturing.current = true;
    setScreenshotPending(true);
    setScreenshotError(null);
    const capturePromise = isPhysicalIos
      ? fetch(physicalIosScreenshotUrl(access.httpBase, access.query.wsTicket, props.device.id), {
          credentials: access.credentials ? "include" : "omit",
        }).then(async (response) => {
          if (!response.ok) {
            throw new DeviceScreenshotError(response.status);
          }
          return response.blob();
        })
      : captureDeviceScreenshot(
          { access, platform: props.device.platform, deviceId: props.device.id },
          // Never aborted: see `capturing` above.
          new AbortController().signal,
        );
    return capturePromise
      .then((image) => {
        const url = URL.createObjectURL(image);
        const link = document.createElement("a");
        link.href = url;
        link.download = `${props.device.name.replace(/[^a-z0-9-]/gi, "-")}-${Date.now()}.png`;
        document.body.append(link);
        link.click();
        link.remove();
        // The browser reads the blob after the click returns.
        window.setTimeout(() => URL.revokeObjectURL(url), DOWNLOAD_URL_LIFETIME_MS);
      })
      .catch((cause: unknown) => {
        if (cause instanceof DeviceScreenshotError && cause.status === 401)
          refreshDeviceHubAccess(props.environmentId);
        setScreenshotError(
          cause instanceof Error ? cause.message : t("surfaceView.screenshotFailed"),
        );
      })
      .finally(() => {
        capturing.current = false;
        setScreenshotPending(false);
      });
  };
  return (
    <>
      <div className="relative flex min-h-0 min-w-0 flex-1 flex-col">
        {isPhysicalIos ? (
          <div
            data-physical-control-bar=""
            className="flex h-8 shrink-0 items-center justify-between gap-2 border-b border-border/60 bg-background px-3 text-xs"
          >
            <div className="flex min-w-0 items-center gap-2 text-muted-foreground">
              <span className="truncate font-medium text-foreground">
                {physicalMeta?.paused === true
                  ? t("settings.deviceSettings.devicePaused")
                  : physicalMeta?.allowControl === true
                    ? t("settings.deviceSettings.deviceControlAllowed")
                    : t("settings.deviceSettings.deviceReadOnly")}
              </span>
              {physicalMeta?.transport ? (
                <span className="shrink-0">
                  ·{" "}
                  {physicalMeta.transport === "usb"
                    ? t("settings.deviceSettings.transportUsb")
                    : t("settings.deviceSettings.transportWifi")}
                </span>
              ) : null}
            </div>
            <div className="flex shrink-0 items-center gap-1.5">
              {physicalMeta?.allowControl === false ? (
                <Button size="xs" variant="outline" disabled={!canConfigure || physicalPending !== null} onClick={() => void runPhysicalControl("enable")}>
                  {t("deviceUi.enableControl")}
                </Button>
              ) : null}
              {physicalMeta?.paused === true ? (
                <Button
                  size="xs"
                  variant="outline"
                  disabled={!canConfigure || physicalPending !== null}
                  onClick={() => void runPhysicalControl("resume")}
                >
                  {t("deviceUi.resume")}
                </Button>
              ) : (
                <>
                  {physicalMeta?.allowControl === true ? (
                    <Button
                      size="xs"
                      variant="ghost"
                      disabled={!canConfigure || physicalPending !== null}
                      onClick={() => void runPhysicalControl("takeover")}
                    >
                      {t("deviceAuth.takeover")}
                    </Button>
                  ) : null}
                  <Button
                    size="xs"
                    variant="outline"
                    disabled={!canConfigure || physicalPending !== null}
                    onClick={() => void runPhysicalControl("pause")}
                  >
                    {t("deviceUi.pause")}
                  </Button>
                </>
              )}
            </div>
          </div>
        ) : props.device.physical && props.device.platform === "android" ? (
          <div data-physical-control-bar="" className="flex h-8 shrink-0 items-center justify-between gap-2 border-b border-border/60 bg-background px-3 text-xs">
            <div className="flex min-w-0 items-center gap-2 text-muted-foreground">
              <span className="truncate font-medium text-foreground">
                {physicalMeta?.paused === true
                  ? t("settings.deviceSettings.devicePaused")
                  : physicalMeta?.allowControl === true
                    ? t("settings.deviceSettings.deviceControlAllowed")
                    : physicalMeta?.allowControl === false
                      ? t("settings.deviceSettings.deviceReadOnly")
                      : t("deviceUi.physical")}
              </span>
              {physicalMeta?.transport ? (
                <span className="shrink-0">
                  ·{" "}
                  {physicalMeta.transport === "usb"
                    ? t("settings.deviceSettings.transportUsb")
                    : t("settings.deviceSettings.transportWifi")}
                </span>
              ) : null}
            </div>
            <div className="flex shrink-0 items-center gap-1.5">
              {physicalMeta?.allowControl === false ? (
                <Button size="xs" variant="outline" disabled={!canConfigure || physicalPending !== null} onClick={() => void runPhysicalControl("androidEnable")}>
                  {t("deviceUi.enableControl")}
                </Button>
              ) : physicalMeta?.allowControl === true ? (
                <Button size="xs" variant="outline" disabled={!canConfigure || physicalPending !== null} onClick={() => void runPhysicalControl("androidDisable")}>
                  {t("deviceUi.disableControl")}
                </Button>
              ) : null}
              {physicalMeta?.paused === true ? <Button size="xs" variant="outline" disabled={!canConfigure || physicalPending !== null} onClick={() => void runPhysicalControl("androidResume")}>{t("deviceUi.resume")}</Button> : null}
              {physicalMeta?.wirelessAdb ? <Button size="xs" variant="outline" disabled={!canConfigure || physicalPending !== null} onClick={() => void runPhysicalControl("disconnect")}>{t("deviceUi.disconnect")}</Button> : null}
            </div>
          </div>
        ) : !props.device.physical && deviceMeta.paused === true ? (
          <div
            data-device-pause-bar=""
            className="flex h-8 shrink-0 items-center justify-between gap-2 border-b border-border/60 bg-background px-3 text-xs"
          >
            <span className="truncate font-medium text-foreground">
              {t("settings.deviceSettings.devicePaused")}
            </span>
            <div className="flex shrink-0 items-center gap-1.5">
              <Button
                size="xs"
                variant="outline"
                disabled={!canConfigure || physicalPending !== null}
                onClick={() => void runPhysicalControl("deviceResume")}
              >
                {t("deviceUi.resume")}
              </Button>
            </div>
          </div>
        ) : null}
        {screenshotError || physicalError || (hostControlsError && !toolsOpen) ? (
          <p role="alert" className="px-3 py-2 text-xs text-destructive">
            {screenshotError ?? physicalError ?? hostControlsError}
          </p>
        ) : null}
        <div className="min-h-0 flex-1">
          <DeviceLiveView
            environmentId={props.environmentId}
            threadId={props.threadId}
            humanInput={deviceMeta.paused === true}
            platform={props.device.platform}
            deviceName={props.device.name}
            deviceDescription={`${props.hostLabel} · ${props.device.version}`}
            deviceId={props.device.id}
            physical={props.device.physical}
            hostId={props.device.hostId}
            visible={props.visible}
            axOverlay={axOverlay}
            allowPhoneView
            renderControls={(view) => (
              <DeviceControlsRail
                platform={props.device.platform}
                physical={props.device.physical}
                hostKind={runsHostCommands ? props.hostKind : undefined}
                handle={view.handle}
                view={view}
                controls={controls}
                screenshotPending={screenshotPending}
                onScreenshot={() => void saveScreenshot()}
                toolsOpen={runsHostCommands && toolsOpen}
                onTools={() => {
                  if (runsHostCommands) setToolsOpen(!toolsOpen);
                }}
                onClose={props.onClose}
                onRemoveFromThread={props.onRemoveFromThread}
                onPowerOff={props.onPowerOff}
                onOpenSettings={props.onOpenSettings}
              />
            )}
          />
        </div>
      </div>
      {toolsOpen && runsHostCommands ? (
        <DeviceToolsPanel
          device={props.device}
          controls={controls}
          hostDiagnostics={props.hostDiagnostics}
          access={access}
          axOverlay={axOverlay}
          onAxOverlayChange={setAxOverlay}
          onClose={() => setToolsOpen(false)}
          className="absolute inset-y-0 right-0 z-10 w-full max-w-72 border-l shadow-lg @[700px]:static @[700px]:w-72 @[700px]:shrink-0 @[700px]:shadow-none"
        />
      ) : null}
    </>
  );
}
