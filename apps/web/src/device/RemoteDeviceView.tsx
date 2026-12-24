// Pen 2 remote device view for the right-panel Device tab: a thread that runs on another machine shows that
// machine's devices (`device_settings {kind: "state"}`), streams live screen frames (`phoneFrame`), and forwards
// tap, swipe, keyboard and hardware-button inputs (`phoneInput`) over Pen 2 (`ui_remote_settings.devices.phone_relay/1`).
import type { DeviceServiceState, DeviceSummary } from "@goat2/contracts";
import type { MachineRef, PhoneRelayButton, PhoneRelayFrame, PhoneRelayInput } from "@goat2/contracts-rs";
import { useEffect, useRef, useState, type KeyboardEvent as ReactKeyboardEvent, type PointerEvent as ReactPointerEvent } from "react";

import type { HostClient } from "../host/client";
import { useOptionalHostClient } from "../host/HostProvider";
import { useHostCapability } from "../host/hostCapabilityHook";
import { threadKey, threadKeyParts } from "../host/threadIdentity.ts";
import { webT } from "../i18n/index.ts";
import { PhoneLiveMirrorCursor } from "../preview-sessions/BrowserLiveMirrorCursor.tsx";
import { readDevicePhysicalMeta } from "../state/device";
import { sanitizeMediaUrl } from "../timeline/assetUrl.ts";
import { useWebT } from "./webI18n";

/** Another machine's device state has no event stream here, so it is read again while the tab is shown. */
export const REMOTE_DEVICE_TAB_POLL_MS = 5000;
/** Live remote phone frame cadence while a remote device is active and visible. */
export const REMOTE_PHONE_FRAME_POLL_MS = 900;
const SWIPE_THRESHOLD_PX = 12;
const ALLOWED_RELAY_KEYS = new Set([
  "Enter",
  "Backspace",
  "Tab",
  "Escape",
  "Delete",
  "ArrowUp",
  "ArrowDown",
  "ArrowLeft",
  "ArrowRight",
  " ",
]);

type T = typeof webT;
type DeviceSelection = { readonly hostId: string; readonly deviceId: string };
type PointerStart = { readonly clientX: number; readonly clientY: number; readonly x: number; readonly y: number; readonly at: number };

const machineLabel = (machine: MachineRef) => machine.name.trim() || machine.nodeId;
const selectionKey = (sel: DeviceSelection) => `${sel.hostId}:${sel.deviceId}`;

function deviceKind(t: T, device: DeviceSummary): string {
  if (device.platform === "ios") return t(device.physical ? "deviceUi.remoteKindIosDevice" : "deviceUi.remoteKindIosSimulator");
  return t(device.physical ? "deviceUi.remoteKindAndroidDevice" : "deviceUi.remoteKindAndroidEmulator");
}

function sessionStatus(t: T, device: DeviceSummary | undefined, threadId: string): string {
  if (!device) return t("deviceUi.remoteStatusStarting");
  const meta = readDevicePhysicalMeta(device);
  if (meta.paused === true) return t("deviceUi.remoteStatusPaused");
  if (meta.waitAuth && (meta.waitAuth.threadId === undefined || meta.waitAuth.threadId === threadId)) {
    return t("deviceUi.remoteStatusWaiting", { reason: meta.waitAuth.reason });
  }
  return t("deviceUi.remoteStatusWorking");
}

function parsePhoneRelayFrame(value: unknown): PhoneRelayFrame | null {
  if (!value || typeof value !== "object" || !("secureScreen" in value)) return null;
  const candidate = value as PhoneRelayFrame;
  return typeof candidate.secureScreen === "boolean" ? candidate : null;
}

function normalizedPoint(element: HTMLElement, clientX: number, clientY: number): { readonly x: number; readonly y: number } {
  const rect = element.getBoundingClientRect();
  if (rect.width <= 0 || rect.height <= 0) return { x: 5000, y: 5000 };
  const clamp = (v: number) => Math.max(0, Math.min(10000, Math.round(v * 10000)));
  return {
    x: clamp((clientX - rect.left) / rect.width),
    y: clamp((clientY - rect.top) / rect.height),
  };
}

function relayKeyFromEvent(event: ReactKeyboardEvent<HTMLElement>): string | null {
  if (event.nativeEvent.isComposing || event.key === "Process" || event.keyCode === 229) return null;
  if (event.metaKey || event.ctrlKey || event.altKey) return null;
  if (event.key === " ") return "Space";
  if (ALLOWED_RELAY_KEYS.has(event.key)) return event.key;
  if (event.key.length === 1 && event.key >= "\u0020" && event.key <= "\u007e") return event.key;
  return null;
}

function RelayButtonIcon({ name }: { readonly name: PhoneRelayButton }) {
  if (name === "back") {
    return (
      <svg viewBox="0 0 16 16" className="size-3.5" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
        <path d="M10.5 3.5 6 8l4.5 4.5" />
      </svg>
    );
  }
  if (name === "home") {
    return (
      <svg viewBox="0 0 16 16" className="size-3.5" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
        <circle cx="8" cy="8" r="4.5" />
      </svg>
    );
  }
  return (
    <svg viewBox="0 0 16 16" className="size-3.5" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <rect x="3.5" y="3.5" width="9" height="9" rx="1.75" />
    </svg>
  );
}

export function RemoteDeviceView(props: { readonly machine: MachineRef; readonly threadId: string; readonly visible: boolean }) {
  const t = useWebT();
  const client = useOptionalHostClient();
  const remoteDevices = useHostCapability(client, "remoteDevices");
  const machine = machineLabel(props.machine);
  if (!client || remoteDevices === false) {
    return (
      <div role="status" className="p-3 text-xs text-muted-foreground [html:lang(ko)_&]:break-keep">
        {t("deviceUi.remoteOutdated", { machine })}
      </div>
    );
  }
  if (remoteDevices === null) {
    return (
      <div role="status" className="p-3 text-xs text-muted-foreground">
        {t("deviceUi.remoteReading", { machine })}
      </div>
    );
  }
  return (
    <RemoteDeviceState key={props.machine.nodeId} client={client} machine={props.machine} threadId={props.threadId} visible={props.visible} />
  );
}

function RemoteDeviceState(props: {
  readonly client: HostClient;
  readonly machine: MachineRef;
  readonly threadId: string;
  readonly visible: boolean;
}) {
  const t = useWebT();
  const { client, machine: machineRef, visible } = props;
  const machine = machineLabel(machineRef);
  const [state, setState] = useState<DeviceServiceState | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [selectedKey, setSelectedKey] = useState<string | null>(null);
  const [liveFrame, setLiveFrame] = useState<{ readonly key: string; readonly data: PhoneRelayFrame } | null>(null);
  const [frameError, setFrameError] = useState<string | null>(null);
  const [inputError, setInputError] = useState<string | null>(null);
  const pointerStartRef = useRef<PointerStart | null>(null);
  const refreshFrameRef = useRef<(() => void) | null>(null);
  const machineNodeId = machineRef.nodeId;
  const machineName = machineRef.name;

  // oxlint-disable-next-line goat/react-effect-budget -- read another machine's device state while the tab is shown and every few seconds (no device event stream crosses Pen 2)
  useEffect(() => {
    if (!visible) return;
    const targetMachine: MachineRef = { nodeId: machineNodeId, name: machineName };
    let live = true;
    const read = async () => {
      const result = await client.command({ type: "device_settings", request: { kind: "state" }, machine: targetMachine } as never);
      if (!live) return;
      if (!result.ok) {
        setError(result.error?.message ?? webT("deviceUi.remoteReadFailed", { machine: machineLabel(targetMachine) }));
        return;
      }
      const value = (result.value as { deviceSettings?: unknown } | undefined)?.deviceSettings;
      if (value && typeof value === "object" && "devices" in value && "sessions" in value) {
        setState(value as DeviceServiceState);
        setError(null);
      }
    };
    void read();
    const timer = setInterval(() => {
      if (typeof document === "undefined" || document.visibilityState === "visible") void read();
    }, REMOTE_DEVICE_TAB_POLL_MS);
    return () => {
      live = false;
      clearInterval(timer);
    };
  }, [client, machineNodeId, machineName, visible]);

  const deviceFor = (hostId: string, deviceId: string) =>
    state?.devices.find((device) => device.hostId === hostId && device.id === deviceId);
  const sessions = state?.sessions.filter((session) => session.threadId === props.threadId) ?? [];
  const running =
    state?.devices.filter(
      (device) =>
        device.booted && !sessions.some((session) => session.hostId === device.hostId && session.deviceId === device.id),
    ) ?? [];

  const availableTargets: ReadonlyArray<DeviceSelection> = [
    ...sessions.map((s) => ({ hostId: s.hostId, deviceId: s.deviceId })),
    ...running.map((d) => ({ hostId: d.hostId, deviceId: d.id })),
  ];
  const activeTarget =
    (selectedKey ? availableTargets.find((item) => selectionKey(item) === selectedKey) : undefined) ??
    availableTargets[0] ??
    null;
  const activeKey = activeTarget ? selectionKey(activeTarget) : null;
  const activeHostId = activeTarget?.hostId ?? null;
  const activeDeviceId = activeTarget?.deviceId ?? null;
  const activeDevice = activeTarget ? deviceFor(activeTarget.hostId, activeTarget.deviceId) : undefined;
  const cursorThreadId = threadKeyParts(props.threadId)
    ? props.threadId
    : threadKey(props.threadId, machineRef);
  const activeDevicePaused = activeDevice ? readDevicePhysicalMeta(activeDevice).paused === true : false;

  // oxlint-disable-next-line goat/react-effect-budget -- polls Pen 2 phoneFrame snapshots for the selected remote device while visible
  useEffect(() => {
    if (!visible || !activeKey || !activeDeviceId || !activeHostId || state?.hostStatus === "disabled") {
      refreshFrameRef.current = null;
      setLiveFrame(null);
      return;
    }
    const targetMachine: MachineRef = { nodeId: machineNodeId, name: machineName };
    let live = true;
    let inFlight = false;
    const readFrame = () => {
      if (inFlight || !live) return;
      inFlight = true;
      void client
        .command({
          type: "device_settings",
          request: { kind: "phoneFrame", hostId: activeHostId, deviceId: activeDeviceId },
          machine: targetMachine,
        } as never)
        .then((result) => {
          if (!live) return;
          if (!result.ok) {
            setLiveFrame(null);
            setFrameError(result.error?.message ?? webT("deviceUi.streamError"));
            return;
          }
          const parsed = parsePhoneRelayFrame((result.value as { deviceSettings?: unknown } | undefined)?.deviceSettings);
          if (parsed) {
            setLiveFrame({ key: activeKey, data: parsed });
            setFrameError(null);
          } else {
            setLiveFrame(null);
            setFrameError(webT("deviceUi.streamError"));
          }
        })
        .catch(() => {
          if (live) {
            setLiveFrame(null);
            setFrameError(webT("deviceUi.streamError"));
          }
        })
        .finally(() => {
          inFlight = false;
        });
    };
    refreshFrameRef.current = readFrame;
    readFrame();
    const timer = setInterval(() => {
      if (typeof document === "undefined" || document.visibilityState === "visible") readFrame();
    }, REMOTE_PHONE_FRAME_POLL_MS);
    return () => {
      live = false;
      refreshFrameRef.current = null;
      clearInterval(timer);
      setLiveFrame(null);
    };
  }, [client, machineNodeId, machineName, visible, activeKey, activeHostId, activeDeviceId, state?.hostStatus]);

  const sendInput = (input: PhoneRelayInput) => {
    if (!activeTarget) return;
    void client
      .command({
        type: "device_settings",
        request: { kind: "phoneInput", hostId: activeTarget.hostId, deviceId: activeTarget.deviceId, input },
        machine: { nodeId: machineNodeId, name: machineName },
      } as never)
      .then((result) => {
        if (!result.ok) {
          setInputError(result.error?.message ?? webT("deviceUi.controlDisabled"));
          return;
        }
        setInputError(null);
        refreshFrameRef.current?.();
      });
  };

  const handleScreenPointerDown = (event: ReactPointerEvent<HTMLDivElement>) => {
    if (event.button !== 0) return;
    event.currentTarget.focus();
    const pt = normalizedPoint(event.currentTarget, event.clientX, event.clientY);
    pointerStartRef.current = { clientX: event.clientX, clientY: event.clientY, x: pt.x, y: pt.y, at: Date.now() };
  };

  const handleScreenPointerUp = (event: ReactPointerEvent<HTMLDivElement>) => {
    const start = pointerStartRef.current;
    pointerStartRef.current = null;
    if (!start) return;
    const end = normalizedPoint(event.currentTarget, event.clientX, event.clientY);
    const dist = Math.hypot(event.clientX - start.clientX, event.clientY - start.clientY);
    if (dist < SWIPE_THRESHOLD_PX) {
      sendInput({ type: "tap", x: end.x, y: end.y });
    } else {
      const durationMs = Math.max(80, Math.min(1500, Date.now() - start.at));
      sendInput({ type: "swipe", x1: start.x, y1: start.y, x2: end.x, y2: end.y, durationMs });
    }
  };

  const handleScreenKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    const key = relayKeyFromEvent(event);
    if (!key) return;
    event.preventDefault();
    event.stopPropagation();
    sendInput({ type: "pressKey", key });
  };

  const currentFrame = activeKey && liveFrame?.key === activeKey ? liveFrame.data : null;
  const frameSrc =
    currentFrame?.frame
      ? sanitizeMediaUrl(`data:${currentFrame.frame.mimeType};base64,${currentFrame.frame.dataBase64}`)
      : null;

  return (
    <div data-remote-device-view="" className="flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto p-3 text-xs">
      <div className="space-y-1">
        <p className="font-medium text-foreground">{t("deviceUi.remoteTitle", { machine })}</p>
        <p className="text-muted-foreground [html:lang(ko)_&]:break-keep">{t("deviceUi.remoteIntro", { machine })}</p>
      </div>
      {error ? (
        <p role="alert" className="text-destructive">
          {error}
        </p>
      ) : null}
      {state === null ? (
        error ? null : (
          <p role="status" className="text-muted-foreground">
            {t("deviceUi.remoteReading", { machine })}
          </p>
        )
      ) : state.hostStatus === "disabled" ? (
        <p role="status" className="text-muted-foreground">
          {t("deviceUi.remoteDisabled", { machine })}
        </p>
      ) : (
        <>
          {activeTarget ? (
            <div data-remote-device-live="" className="flex flex-col items-center gap-2 rounded-lg border border-border/60 bg-[var(--surface-code-well)] p-2.5">
              <div className="flex w-full items-center justify-between gap-2 text-xs text-muted-foreground">
                <span className="truncate font-medium text-foreground">{activeDevice?.name ?? activeTarget.deviceId}</span>
                {currentFrame?.secureScreen && currentFrame.reason !== "secure_state_unknown" ? (
                  <span role="status" data-remote-device-secure="" className="shrink-0 rounded-md bg-[var(--surface-bevel-inner)] px-2 py-1">
                    {t("deviceUi.secureScreenStatus")}
                  </span>
                ) : null}
                {activeDevice ? <span className="shrink-0">{deviceKind(t, activeDevice)}</span> : null}
              </div>
              {frameSrc ? (
                <div
                  role="application"
                  tabIndex={0}
                  aria-label={activeDevice?.name ?? activeTarget.deviceId}
                  data-remote-device-screen=""
                  className="relative max-h-[420px] w-fit cursor-pointer overflow-hidden rounded-md border border-border/60 outline-none focus-visible:ring-2 focus-visible:ring-[var(--goat2-focus-ring)]"
                  onPointerDown={handleScreenPointerDown}
                  onPointerUp={handleScreenPointerUp}
                  onPointerCancel={() => { pointerStartRef.current = null; }}
                  onContextMenu={(ev) => ev.preventDefault()}
                  onKeyDown={handleScreenKeyDown}
                >
                  <img
                    src={frameSrc}
                    alt={activeDevice?.name ?? activeTarget.deviceId}
                    draggable={false}
                    className="block max-h-[420px] w-auto select-none object-contain"
                  />
                  {visible && !currentFrame?.secureScreen ? (
                    <PhoneLiveMirrorCursor
                      threadId={cursorThreadId}
                      deviceId={activeTarget.deviceId}
                      humanInput={activeDevicePaused}
                      fit="contain"
                      frameWidth={currentFrame?.frame?.width ?? 0}
                      frameHeight={currentFrame?.frame?.height ?? 0}
                    />
                  ) : null}
                </div>
              ) : frameError ? (
                <p role="alert" className="py-6 text-center text-destructive">
                  {frameError}
                </p>
              ) : currentFrame ? (
                <p role="status" data-remote-device-no-picture="" className="py-6 text-center text-muted-foreground [html:lang(ko)_&]:break-keep">
                  {t("deviceUi.remoteNoPicture", { machine })}
                </p>
              ) : (
                <p role="status" className="py-6 text-center text-muted-foreground">
                  {t("deviceUi.remoteReading", { machine })}
                </p>
              )}
              <div className="flex items-center gap-1.5" role="toolbar" aria-label={t("deviceUi.tools")}>
                {(
                  [
                    { name: "back", label: t("deviceUi.back") },
                    { name: "home", label: t("deviceUi.home") },
                    { name: "appSwitcher", label: t("deviceUi.appSwitcher") },
                  ] as const
                ).map((btn) => (
                  <button
                    key={btn.name}
                    type="button"
                    aria-label={btn.label}
                    onClick={() => sendInput({ type: "button", name: btn.name })}
                    className="inline-flex h-7 items-center gap-1.5 rounded-md border border-border/60 bg-[var(--surface-bevel-inner)] px-2.5 text-xs font-medium text-foreground transition-colors hover:bg-[var(--surface-row-hover)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--goat2-focus-ring)]"
                  >
                    <RelayButtonIcon name={btn.name} />
                    <span>{btn.label}</span>
                  </button>
                ))}
              </div>
              {inputError ? (
                <p role="alert" className="w-full text-center text-xs text-destructive">
                  {inputError}
                </p>
              ) : null}
            </div>
          ) : null}
          {sessions.length > 0 ? (
            <ul aria-label={t("deviceUi.remoteThreadDevices")} className="divide-y divide-border/60 rounded-md border border-border/60">
              {sessions.map((session) => {
                const device = deviceFor(session.hostId, session.deviceId);
                const key = selectionKey({ hostId: session.hostId, deviceId: session.deviceId });
                const selected = key === activeKey;
                return (
                  <li
                    key={key}
                    data-remote-device-session=""
                    className={selected ? "bg-[var(--surface-row-selected)]" : undefined}
                  >
                    <button
                      type="button"
                      onClick={() => setSelectedKey(key)}
                      className="flex w-full items-center justify-between gap-3 px-3 py-2 text-left hover:bg-[var(--surface-row-hover)]"
                    >
                      <span className="min-w-0">
                        <span className="block truncate font-medium text-foreground">{device?.name ?? session.deviceId}</span>
                        <span className="block truncate text-muted-foreground">
                          {device
                            ? `${deviceKind(t, device)} · ${device.version}`
                            : t(session.platform === "ios" ? "deviceUi.remotePlatformIos" : "deviceUi.remotePlatformAndroid")}
                        </span>
                      </span>
                      <span className="shrink-0 text-muted-foreground">{sessionStatus(t, device, props.threadId)}</span>
                    </button>
                  </li>
                );
              })}
            </ul>
          ) : (
            <p role="status" className="text-muted-foreground">
              {t("deviceUi.remoteNoSession", { machine })}
            </p>
          )}
          {running.length > 0 ? (
            <div className="space-y-1">
              <p className="text-muted-foreground">{t("deviceUi.remoteAlsoRunning", { machine })}</p>
              <ul data-remote-device-running="" className="space-y-0.5">
                {running.map((device) => {
                  const key = selectionKey({ hostId: device.hostId, deviceId: device.id });
                  const selected = key === activeKey;
                  return (
                    <li key={key}>
                      <button
                        type="button"
                        onClick={() => setSelectedKey(key)}
                        className={`block w-full truncate rounded-sm px-2 py-1 text-left text-foreground hover:bg-[var(--surface-row-hover)] ${selected ? "bg-[var(--surface-row-selected)] font-medium" : ""}`}
                      >
                        {device.name} <span className="text-muted-foreground">· {deviceKind(t, device)}</span>
                      </button>
                    </li>
                  );
                })}
              </ul>
            </div>
          ) : null}
        </>
      )}
    </div>
  );
}
