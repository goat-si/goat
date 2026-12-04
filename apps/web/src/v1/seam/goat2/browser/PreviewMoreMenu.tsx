// GOAT 2 browser tab overflow menu (v1 apps/web/src/components/preview/PreviewMoreMenu.tsx @ 916b5ccc1b2).
// Exposes the controls supported by window.goat2Desktop.preview: Hard reload, Open DevTools, Device toolbar toggle,
// Mute / Unmute tab, and Zoom In / Out / Reset.
import type { MouseEvent } from "react";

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
  return (
    <Tooltip>
      <TooltipTrigger
        render={
          <MenuTrigger
            render={<Button variant="ghost" size="icon-xs" type="button" aria-label="Preview menu" />}
          />
        }
      >
        <MoreVertical />
      </TooltipTrigger>
      <TooltipPopup>More</TooltipPopup>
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
  const zoomLabel = `${Math.round(zoomFactor * 100)}%`;
  const disabled = !enabled;
  return (
    <Menu>
      <MenuTriggerButton />
      <MenuPopup align="end" sideOffset={6}>
        <MenuItem onClick={actions.hardReload} disabled={disabled}>
          Hard reload
        </MenuItem>
        <MenuItem onClick={actions.openDevTools} disabled={disabled}>
          Open DevTools
        </MenuItem>
        {onToggleDeviceToolbar ? (
          <MenuItem onClick={onToggleDeviceToolbar} disabled={disabled}>
            {deviceToolbarVisible ? "Hide device toolbar" : "Show device toolbar"}
          </MenuItem>
        ) : null}
        <MenuItem onClick={actions.toggleAudioMuted} disabled={disabled}>
          {audioMuted ? "Unmute tab" : "Mute tab"}
        </MenuItem>
        <MenuSeparator />
        <MenuItem
          closeOnClick={false}
          onClick={(event: MouseEvent) => event.preventDefault()}
          className="justify-between"
          disabled={disabled}
        >
          <span>Zoom</span>
          <span className="flex items-center gap-1">
            <Button
              variant="outline"
              size="icon-xs"
              type="button"
              onClick={actions.zoomOut}
              aria-label="Zoom out"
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
              aria-label="Zoom in"
              disabled={disabled}
            >
              <PlusIcon />
            </Button>
            <Button
              variant="ghost"
              size="icon-xs"
              type="button"
              onClick={actions.resetZoom}
              aria-label="Reset zoom"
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
