// Portrait mobile/physical device mini-popup helpers for PreviewSessionStack.
// Keeps 0 useEffect hooks by using a React 19 ref cleanup callback for the non-passive wheel shield.
import { useState } from "react";
import { LOCAL_DEVICE_HOST_ID, type DeviceServiceState } from "@goat2/contracts";
import { PhoneUseIcon } from "../components/icons/SurfaceUseIcons.tsx";
import { Popover, PopoverPopup, PopoverTrigger } from "../components/ui/popover";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../components/ui/tooltip";
import { useWebT } from "../i18n/index.ts";
import { readDevicePhysicalMeta } from "../state/device.ts";
import { AGENT_CARDS_SCROLL_ATTRIBUTE } from "./NativeBrowserPicture.tsx";
import type { PreviewCard } from "./PreviewSessionStack.tsx";

export const DEVICE_CARD_WIDTH_PX = 156;
export const DEVICE_CARD_EXPANDED_WIDTH = "min(280px, 75vw)";

/**
 * React 19 ref cleanup callback attaching a non-passive `wheel` listener so scrolling over a
 * passive portrait phone preview forwards scroll deltas to the stack without leaking into the viewport.
 */
export function attachDeviceWheelShield(node: HTMLDivElement | null): (() => void) | undefined {
  if (!node) return undefined;
  const onWheel = (event: WheelEvent) => {
    event.preventDefault();
    event.stopPropagation();
    node.closest(`[${AGENT_CARDS_SCROLL_ATTRIBUTE}]`)?.scrollBy({
      left: event.deltaX,
      top: event.deltaY,
    });
  };
  node.addEventListener("wheel", onWheel, { passive: false });
  return () => node.removeEventListener("wheel", onWheel);
}

export function DeviceCardShield({
  onShieldClick,
}: {
  readonly onShieldClick: () => void;
}) {
  return (
    <div
      ref={attachDeviceWheelShield}
      data-device-card-shield=""
      aria-hidden="true"
      className="pointer-events-auto absolute inset-0 bg-transparent"
      onPointerDown={(event) => {
        event.preventDefault();
        event.stopPropagation();
      }}
      onMouseDown={(event) => {
        event.preventDefault();
        event.stopPropagation();
      }}
      onClick={(event) => {
        event.preventDefault();
        event.stopPropagation();
        onShieldClick();
      }}
    />
  );
}

export function DeviceSessionInfoButton({
  platform,
  physical = false,
  device,
  thread,
  isRemote = false,
  onOpenChange,
}: {
  readonly platform?: "ios" | "android" | undefined;
  readonly physical?: boolean | undefined;
  readonly device: string | null;
  readonly thread: string;
  readonly isRemote?: boolean | undefined;
  readonly onOpenChange?: ((open: boolean) => void) | undefined;
}) {
  const t = useWebT();
  const [popoverOpen, setPopoverOpen] = useState(false);
  const [tooltipOpen, setTooltipOpen] = useState(false);
  const platformLabel =
    platform === "ios"
      ? "iOS"
      : platform === "android"
        ? "Android"
        : t("previewSessions.deviceTarget");
  const scopeLabel = physical
    ? t("previewSessions.devicePhysical")
    : t("previewSessions.deviceSimulator");
  const accessibleLabel = device
    ? t("browser.enginePill.onDevice", { engine: platformLabel, device })
    : platformLabel;
  const tooltipText = device
    ? accessibleLabel
    : t("browser.enginePill.onDevice", { engine: platformLabel, device: scopeLabel });

  const handleOpenChange = (open: boolean) => {
    setPopoverOpen(open);
    if (open) setTooltipOpen(false);
    onOpenChange?.(open);
  };

  return (
    <Popover open={popoverOpen} onOpenChange={handleOpenChange}>
      <Tooltip
        open={popoverOpen ? false : tooltipOpen}
        onOpenChange={(next, details) => {
          if (details.reason === "escape-key") {
            details.cancel();
            details.allowPropagation();
            setTooltipOpen(false);
            return;
          }
          setTooltipOpen(next);
        }}
      >
        <TooltipTrigger
          render={
            <PopoverTrigger
              render={
                <button
                  type="button"
                  data-card-session-info="device"
                  aria-label={accessibleLabel}
                  onClick={(event) => event.stopPropagation()}
                  className="pointer-events-auto absolute top-2 left-2 flex size-6 shrink-0 items-center justify-center rounded-full border border-border bg-popover text-popover-foreground shadow-sm transition-colors duration-[90ms] ease-out hover:duration-0 outline-none hover:bg-accent hover:text-foreground focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
                />
              }
            />
          }
        >
          <PhoneUseIcon aria-hidden="true" className="size-3.5 shrink-0" />
          {isRemote ? (
            <span
              aria-hidden="true"
              data-browser-engine-remote-dot=""
              className="absolute -right-0.5 -bottom-0.5 size-2 rounded-full bg-foreground ring-1 ring-popover"
            />
          ) : null}
        </TooltipTrigger>
        <TooltipPopup side="top">{tooltipText}</TooltipPopup>
      </Tooltip>
      <PopoverPopup side="bottom" align="start" padding="none" className="w-60 p-3">
        <div data-card-session-popover="device" className="space-y-2 text-xs">
          <div className="flex items-center justify-between gap-2">
            <span className="truncate font-semibold text-foreground">{platformLabel}</span>
            <span className="shrink-0 text-muted-foreground">{scopeLabel}</span>
          </div>
          <div className="space-y-1 text-muted-foreground">
            {device ? (
              <div className="truncate">
                {t("fleet.table.colMachine")}
                {": "}
                <span className="text-foreground">{device}</span>
              </div>
            ) : null}
            <div className="truncate">
              {t("composer.thread")}
              {": "}
              <span className="text-foreground">{thread}</span>
            </div>
          </div>
        </div>
      </PopoverPopup>
    </Popover>
  );
}

/** The session's host listed every device of its platform, so a device it does not name is gone. */
function deviceListIsComplete(state: DeviceServiceState, session: DeviceServiceState["sessions"][number]): boolean {
  const host = state.hostStatuses[session.hostId];
  const status = host?.status ?? (session.hostId === LOCAL_DEVICE_HOST_ID ? state.hostStatus : undefined);
  return (
    status === "ready" &&
    host?.incompletePlatforms?.includes(session.platform) !== true &&
    !(session.platform === "android" && host?.androidDiscoveryIncomplete === true)
  );
}

/** Map active host DeviceSessions onto unified portrait `PreviewCard` entries (`kind === "device"`). */
export function deviceSessionsToPreviewCards(input: {
  readonly state: DeviceServiceState;
  readonly threadTitleById: (threadId: string) => string;
}): PreviewCard[] {
  if (input.state.hostStatus === "disabled" || input.state.sessions.length === 0) {
    return [];
  }
  const byKey = new Map(
    input.state.devices.map((d) => [`${d.hostId}:${d.id}`, d] as const),
  );
  const cards: PreviewCard[] = [];
  for (const session of input.state.sessions) {
    const device = byKey.get(`${session.hostId}:${session.deviceId}`);
    const meta = device ? readDevicePhysicalMeta(device) : null;
    // A session can outlive its device (unplugged, or a simulator quit elsewhere): that card never reads as working.
    const status: PreviewCard["status"] =
      device === undefined
        ? "stopped"
        : meta?.paused === true
          ? "paused"
          : meta?.waitAuth
            ? "waiting"
            : "working";
    cards.push({
      id: JSON.stringify([session.threadId, "device", session.hostId, session.deviceId]),
      threadId: session.threadId,
      target: device?.name ?? session.deviceId,
      thread: input.threadTitleById(session.threadId),
      status,
      kind: "device",
      deviceId: session.deviceId,
      deviceHostId: session.hostId,
      devicePlatform: session.platform,
      ...(device?.physical ? { devicePhysical: true } : {}),
      ...(device === undefined && deviceListIsComplete(input.state, session) ? { ended: true as const } : {}),
      ...(meta?.waitAuth?.reason ? { handoffReason: meta.waitAuth.reason } : {}),
    });
  }
  return cards;
}
