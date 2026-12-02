// GOAT 2 browser tab overflow menu (v1 apps/web/src/components/preview/PreviewMoreMenu.tsx @ 916b5ccc1b2).
// Exposes the controls supported by window.goat2Desktop.preview: Hard reload, Open DevTools, Device toolbar toggle,
// Mute / Unmute tab, and Zoom In / Out / Reset.
import {
  MinusIcon as Minus,
  MoreVerticalIcon as MoreVertical,
  PlusIcon,
  RotateCcwIcon as RotateCcw,
} from "../../../components/solar";
import { Button, buttonVariants } from "../../../components/ui/button";
import {
  Menu,
  MenuGroup,
  MenuGroupLabel,
  MenuItem,
  MenuPopup,
  MenuSeparator,
  MenuTrigger,
} from "../../../components/ui/menu";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../../../components/ui/tooltip";
import { cn } from "../../../lib/utils";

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
  readonly onToggleDeviceToolbar: () => void;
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
        <MenuItem onClick={onToggleDeviceToolbar} disabled={disabled}>
          {deviceToolbarVisible ? "Hide device toolbar" : "Show device toolbar"}
        </MenuItem>
        <MenuItem onClick={actions.toggleAudioMuted} disabled={disabled}>
          {audioMuted ? "Unmute tab" : "Mute tab"}
        </MenuItem>
        <MenuSeparator />
        <MenuGroup className="flex items-center justify-between gap-2 px-2 py-1">
          <MenuGroupLabel className="p-0 text-sm font-normal text-foreground">
            Zoom
          </MenuGroupLabel>
          <span className="flex items-center gap-1">
            <MenuItem
              closeOnClick={false}
              onClick={actions.zoomOut}
              aria-label="Zoom out"
              disabled={disabled}
              className={cn(
                buttonVariants({ variant: "outline", size: "icon-xs" }),
                "min-h-0 justify-center p-0 [&>svg]:mx-0",
              )}
            >
              <Minus />
            </MenuItem>
            <span
              aria-live="polite"
              className="min-w-12 text-center text-xs tabular-nums text-muted-foreground"
            >
              {zoomLabel}
            </span>
            <MenuItem
              closeOnClick={false}
              onClick={actions.zoomIn}
              aria-label="Zoom in"
              disabled={disabled}
              className={cn(
                buttonVariants({ variant: "outline", size: "icon-xs" }),
                "min-h-0 justify-center p-0 [&>svg]:mx-0",
              )}
            >
              <PlusIcon />
            </MenuItem>
            <MenuItem
              closeOnClick={false}
              onClick={actions.resetZoom}
              aria-label="Reset zoom"
              disabled={disabled}
              className={cn(
                buttonVariants({ variant: "ghost", size: "icon-xs" }),
                "min-h-0 justify-center p-0 [&>svg]:mx-0",
              )}
            >
              <RotateCcw />
            </MenuItem>
          </span>
        </MenuGroup>
      </MenuPopup>
    </Menu>
  );
}
