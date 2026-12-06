// GOAT 2 browser tab overflow menu (v1 apps/web/src/components/preview/PreviewMoreMenu.tsx @ 916b5ccc1b2).
// Exposes the controls supported by window.goat2Desktop.preview: Hard reload, Open DevTools, Device toolbar toggle,
// Mute / Unmute tab, and Zoom In / Out / Reset.
import type { MouseEvent } from "react";
import { useWebT } from "../../../../i18n/index";

import {
  MinusIcon as Minus,
  MoreVerticalIcon as MoreVertical,
  PlusIcon,
  RotateCcwIcon as RotateCcw,
} from "../../../components/solar";
import { Button } from "../../../components/ui/button";
import {
  Menu,
  MenuItem,
  MenuPopup,
  MenuSeparator,
  MenuTrigger,
} from "../../../components/ui/menu";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../../../components/ui/tooltip";

export interface PreviewMoreMenuActions {
  readonly hardReload: () => void;
  readonly openDevTools: () => void;
  readonly zoomIn: () => void;
  readonly zoomOut: () => void;
  readonly resetZoom: () => void;
  readonly toggleAudioMuted: () => void;
  readonly clearCookies?: (() => void) | undefined;
  readonly clearCache?: (() => void) | undefined;
}

interface PreviewMoreMenuProps {
  readonly enabled: boolean;
  readonly actions: PreviewMoreMenuActions;
  readonly zoomFactor: number;
  readonly audioMuted: boolean;
  readonly deviceToolbarVisible: boolean;
  readonly onToggleDeviceToolbar: (() => void) | undefined;
}

function MenuTriggerButton() {
  const t = useWebT();
  return (
    <Tooltip>
      <TooltipTrigger
        render={
          <MenuTrigger
            render={<Button variant="ghost" size="icon-xs" type="button" aria-label={t("browser.preview.menuAria")} />}
          />
        }
      >
        <MoreVertical />
      </TooltipTrigger>
      <TooltipPopup>{t("providers.catalog.groupMore")}</TooltipPopup>
    </Tooltip>
  );
}

export function PreviewMoreMenu({
  enabled,
  actions,
  zoomFactor,
  audioMuted,
  deviceToolbarVisible,
  onToggleDeviceToolbar,
}: PreviewMoreMenuProps) {
  const t = useWebT();
  const zoomLabel = `${Math.round(zoomFactor * 100)}%`;
  const disabled = !enabled;
  return (
    <Menu>
      <MenuTriggerButton />
      <MenuPopup align="end" sideOffset={6}>
        <MenuItem onClick={actions.hardReload} disabled={disabled}>
          {t("browser.preview.hardReload")}
        </MenuItem>
        <MenuItem onClick={actions.openDevTools} disabled={disabled}>
          {t("browser.preview.openDevTools")}
        </MenuItem>
        {onToggleDeviceToolbar ? (
          <MenuItem onClick={onToggleDeviceToolbar} disabled={disabled}>
            {deviceToolbarVisible ? t("browser.preview.hideDeviceToolbar") : t("browser.preview.showDeviceToolbar")}
          </MenuItem>
        ) : null}
        <MenuItem onClick={actions.toggleAudioMuted} disabled={disabled}>
          {audioMuted ? t("browser.preview.unmuteTab") : t("browser.preview.muteTab")}
        </MenuItem>
        {actions.clearCookies || actions.clearCache ? (
          <>
            <MenuSeparator />
            {actions.clearCookies ? (
              <MenuItem onClick={actions.clearCookies} disabled={disabled}>
                {t("browser.preview.clearCookies")}
              </MenuItem>
            ) : null}
            {actions.clearCache ? (
              <MenuItem onClick={actions.clearCache} disabled={disabled}>
                {t("browser.preview.clearCache")}
              </MenuItem>
            ) : null}
          </>
        ) : null}
        <MenuSeparator />
        <MenuItem
          closeOnClick={false}
          onClick={(event: MouseEvent) => event.preventDefault()}
          className="justify-between"
          disabled={disabled}
        >
          <span>{t("browser.preview.zoom")}</span>
          <span className="flex items-center gap-1">
            <Button
              variant="outline"
              size="icon-xs"
              type="button"
              onClick={actions.zoomOut}
              aria-label={t("browser.preview.zoomOut")}
              disabled={disabled}
            >
              <Minus />
            </Button>
            <span className="min-w-12 text-center text-xs tabular-nums text-muted-foreground">
              {zoomLabel}
            </span>
            <Button
              variant="outline"
              size="icon-xs"
              type="button"
              onClick={actions.zoomIn}
              aria-label={t("browser.preview.zoomIn")}
              disabled={disabled}
            >
              <PlusIcon />
            </Button>
            <Button
              variant="ghost"
              size="icon-xs"
              type="button"
              onClick={actions.resetZoom}
              aria-label={t("browser.preview.resetZoom")}
              disabled={disabled}
            >
              <RotateCcw />
            </Button>
          </span>
        </MenuItem>
      </MenuPopup>
    </Menu>
  );
}
