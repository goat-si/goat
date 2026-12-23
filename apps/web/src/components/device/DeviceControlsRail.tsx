import { useWebT } from "~/device/webI18n";
import type { DeviceHostSummary, DevicePlatform } from "@goat2/contracts";
import {
  BellIcon as Bell,
  CameraIcon as Camera,
  ChevronLeftIcon as ChevronLeft,
  HomeIcon as Home,
  KeyboardIcon as Keyboard,
  LayersIcon as Layers,
  BoxIcon as Box,
  MaximizeIcon as Maximize,
  EllipsisIcon as MoreHorizontal,
  PowerIcon as Power,
  RotateCcwIcon as RotateCcw,
  SlidersHorizontalIcon as SlidersHorizontal,
  SmartphoneIcon as Smartphone,
  SquareIcon as Square,
  TextIcon as Type,
  UnlinkIcon as Unlink,
  XIcon as X,
  MoonIcon,
  SunIcon,
} from "~/components/solar";
import type { ReactNode } from "react";
import { Button } from "~/components/ui/button";
import {
  Menu,
  MenuItem,
  MenuPopup,
  MenuSeparator,
  MenuTrigger,
  MenuRadioGroup,
  MenuRadioItem,
  MenuRadioItemIndicator,
} from "~/components/ui/menu";
import { Tooltip, TooltipPopup, TooltipTrigger } from "~/components/ui/tooltip";
import type { DeviceStreamHandle, DeviceViewControls } from "./DeviceStreamView";
import type { DeviceControls } from "./useDeviceControls";

export function DeviceControlsRail(props: {
  platform: DevicePlatform;
  physical?: boolean;
  hostKind: DeviceHostSummary["kind"] | undefined;
  handle: DeviceStreamHandle | null;
  view: DeviceViewControls;
  controls: DeviceControls;
  screenshotPending: boolean;
  onScreenshot: () => void;
  toolsOpen: boolean;
  onTools: () => void;
  onClose: () => void;
  /** Ends the thread's session and leaves the device running. */
  onRemoveFromThread?: (() => void) | undefined;
  onPowerOff: () => void;
  onOpenSettings?: (() => void) | undefined;
}) {
  const t = useWebT();
  const { view, handle, controls } = props;
  const popupSide = "left";
  const settings = controls.detail?.settings;
  const inputDisabled = !handle?.inputConnected;
  const runsHostCommands = !props.physical && (props.hostKind === "local" || props.hostKind === "ssh");
  const nextAppearance = settings?.appearance === "dark" ? "light" : "dark";
  return (
    <aside
      aria-label={t("deviceUi.tools")}
      data-layout="rail"
      className="pointer-events-none absolute inset-y-0 right-0 z-10 flex w-14 flex-col items-center gap-2 overflow-y-auto [justify-content:safe_center] py-3 pr-2 [scrollbar-width:none]"
    >
      <div className="pointer-events-auto flex shrink-0 flex-col items-center gap-1 overflow-y-auto rounded-full border border-border/50 bg-background p-2 shadow-sm [scrollbar-width:none]">
        {props.physical ? <>
          <RailButton tooltipSide={popupSide} label={t("deviceUi.lockWake")} disabled={inputDisabled} onClick={() => handle?.pressButton("power")}><Power /></RailButton>
          {props.platform === "ios" ? <>
            <RailButton tooltipSide={popupSide} label={t("deviceUi.volumeUp")} disabled={inputDisabled} onClick={() => handle?.pressButton("volumeUp")}>+</RailButton>
            <RailButton tooltipSide={popupSide} label={t("deviceUi.volumeDown")} disabled={inputDisabled} onClick={() => handle?.pressButton("volumeDown")}>−</RailButton>
          </> : null}
        </> : null}
        <RailButton
          tooltipSide={popupSide}
          label={t("deviceUi.home")}
          disabled={inputDisabled}
          onClick={() => handle?.pressButton("home")}
        >
          <Home />
        </RailButton>
        {props.physical && props.platform === "ios" ? (
          <>
            <RailButton
              tooltipSide={popupSide}
              label={t("deviceUi.appSwitcher")}
              disabled={inputDisabled}
              onClick={() => handle?.pressButton("appSwitcher")}
            >
              <Layers />
            </RailButton>
            <RailButton
              tooltipSide={popupSide}
              label={t("deviceUi.controlCenter")}
              disabled={inputDisabled}
              onClick={() => handle?.pressButton("controlCenter")}
            >
              <SlidersHorizontal />
            </RailButton>
            <RailButton
              tooltipSide={popupSide}
              label={t("deviceUi.notificationCenter")}
              disabled={inputDisabled}
              onClick={() => handle?.pressButton("notificationCenter")}
            >
              <Bell />
            </RailButton>
          </>
        ) : null}
        {props.platform === "android" ? (
          <>
            <RailButton
              tooltipSide={popupSide}
              label={t("deviceUi.back")}
              disabled={inputDisabled}
              onClick={() => handle?.pressButton("back")}
            >
              <ChevronLeft />
            </RailButton>
            <RailButton
              tooltipSide={popupSide}
              label={t("deviceUi.recents")}
              disabled={inputDisabled}
              onClick={() => handle?.pressButton("recents")}
            >
              <Square />
            </RailButton>
            {runsHostCommands ? (
              <Menu>
                <MenuTrigger
                  render={
                    <Button
                      size="icon-sm"
                      variant="ghost"
                      aria-label={t("deviceUi.rotate")}
                      disabled={controls.disabled}
                    />
                  }
                >
                  <RotateCcw />
                </MenuTrigger>
                <MenuPopup side={popupSide}>
                  <MenuItem
                    onClick={() => void controls.act({ type: "setOrientation", value: "portrait" })}
                  >
                    {t("deviceUi.portrait")}
                  </MenuItem>
                  <MenuItem
                    onClick={() =>
                      void controls.act({ type: "setOrientation", value: "landscape_left" })
                    }
                  >
                    {t("deviceUi.landscape")}
                  </MenuItem>
                </MenuPopup>
              </Menu>
            ) : null}
          </>
        ) : (
          <RailButton
            tooltipSide={popupSide}
            label={t("deviceUi.rotate")}
            disabled={inputDisabled || !!view.keyboard?.attached}
            onClick={() => handle?.rotate()}
          >
            <RotateCcw />
          </RailButton>
        )}
        {runsHostCommands ? (
          <>
            <RailDivider />
            <RailButton
              tooltipSide={popupSide}
              label={t(nextAppearance === "light" ? "deviceUi.light" : "deviceUi.dark")}
              disabled={controls.disabled || !settings?.appearance}
              onClick={() => void controls.act({ type: "setAppearance", value: nextAppearance })}
            >
              {settings?.appearance === "dark" ? <SunIcon /> : <MoonIcon />}
            </RailButton>
            <Menu>
              <MenuTrigger
                render={
                  <Button
                    size="icon-sm"
                    variant="ghost"
                    aria-label={t("deviceUi.textSize")}

                    disabled={controls.disabled || !settings?.textSize}
                  />
                }
              >
                <Type />
              </MenuTrigger>
              <MenuPopup side={popupSide} className="min-w-40">
                <MenuRadioGroup
                  value={settings?.textSize ?? ""}
                  onValueChange={(value) => {
                    if (
                      value === "small" ||
                      value === "default" ||
                      value === "large" ||
                      value === "extra-large"
                    )
                      void controls.act({ type: "setTextSize", value });
                  }}
                >
                  {(
                    [
                      ["small", "deviceUi.small"],
                      ["default", "deviceUi.defaultSize"],
                      ["large", "deviceUi.large"],
                      ["extra-large", "deviceUi.extraLarge"],
                    ] as const
                  ).map(([value, label]) => (
                    <MenuRadioItem key={value} value={value}>
                      <span className="flex items-center gap-2">
                        <span className="flex-1">{t(label)}</span>
                        <MenuRadioItemIndicator />
                      </span>
                    </MenuRadioItem>
                  ))}
                </MenuRadioGroup>
              </MenuPopup>
            </Menu>
            <RailButton
              tooltipSide={popupSide}
              label={t("deviceUi.tools")}
              pressed={props.toolsOpen}
              onClick={props.onTools}
            >
              <SlidersHorizontal />
            </RailButton>
          </>
        ) : null}
        <RailButton
          tooltipSide={popupSide}
          label={t(props.screenshotPending ? "deviceUi.capturing" : "deviceUi.screenshot")}
          disabled={!view.streaming || props.screenshotPending}
          onClick={props.onScreenshot}
        >
          <Camera />
        </RailButton>
        <Menu>
          <MenuTrigger
            render={
              <Button
                size="icon-sm"
                variant="ghost"
                aria-label={t("deviceUi.more")}

              />
            }
          >
            <MoreHorizontal />
          </MenuTrigger>
          <MenuPopup side={popupSide} align="end">
            {props.onOpenSettings ? <MenuItem onClick={props.onOpenSettings}>{t("deviceUi.deviceSettings")}</MenuItem> : null}
            <MenuItem onClick={props.onClose}>
              <X />
              {t("deviceUi.closePanel")}
            </MenuItem>
            {props.onRemoveFromThread ? (
              <MenuItem onClick={props.onRemoveFromThread}>
                <Unlink />
                {t("deviceUi.removeFromThread")}
              </MenuItem>
            ) : null}
            {!props.physical && <><MenuSeparator />
            <MenuItem variant="destructive" onClick={props.onPowerOff}>
              <Power />
              {t("deviceUi.powerOff")}
            </MenuItem></>}
          </MenuPopup>
        </Menu>
        <RailDivider />
        <RailButton
          tooltipSide={popupSide}
          label={t("deviceUi.view3d")}
          pressed={view.phone}
          disabled={!view.streaming || !!view.phoneUnavailableReason}
          description={view.phoneUnavailableReason ?? undefined}
          onClick={view.showPhone}
        >
          <Box />
        </RailButton>
        <RailButton
          tooltipSide={popupSide}
          label={t("deviceUi.flatView")}
          pressed={!view.phone}
          disabled={!view.streaming}
          onClick={view.showFlat}
        >
          <Smartphone />
        </RailButton>
        {view.keyboard ? (
          <RailButton
            tooltipSide={popupSide}
            label={t(view.keyboard.attached ? "deviceUi.detach" : "deviceUi.attach")}
            pressed={view.keyboard.attached}
            onClick={view.keyboard.toggle}
          >
            <Keyboard />
          </RailButton>
        ) : null}
        {view.phone ? (
          <RailButton tooltipSide={popupSide} label={t("deviceUi.reset3d")} onClick={view.resetView}>
            <Maximize />
          </RailButton>
        ) : null}
      </div>
      {view.foldingControls}
    </aside>
  );
}

function RailDivider() {
  return <div aria-hidden className="my-1 h-px w-5 shrink-0 bg-border/70" />;
}

function RailButton(props: {
  tooltipSide: "left" | "bottom";
  label: string;
  description?: string | undefined;
  disabled?: boolean;
  pressed?: boolean;
  onClick: () => void;
  children: ReactNode;
}) {
  const button = (
    <Button
      size="icon-sm"
      variant={props.pressed ? "secondary" : "ghost"}
      aria-label={props.label}
      aria-pressed={props.pressed}
      disabled={props.disabled}
      onClick={props.onClick}
    >
      {props.children}
    </Button>
  );
  return (
    <Tooltip>
      {props.disabled && props.description ? (
        <TooltipTrigger
          render={
            <span className="inline-flex" tabIndex={0} role="group" aria-label={props.label} />
          }
        >
          {button}
        </TooltipTrigger>
      ) : (
        <TooltipTrigger render={button} />
      )}
      <TooltipPopup side={props.tooltipSide}>{props.description ?? props.label}</TooltipPopup>
    </Tooltip>
  );
}
