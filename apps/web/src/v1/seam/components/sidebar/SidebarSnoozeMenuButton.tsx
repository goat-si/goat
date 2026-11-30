// Seam (adapted from GOAT v1 apps/web/src/components/sidebar/SidebarSnoozeMenuButton.tsx @916b5ccc1b2, MIT;
// docs/PROVENANCE.md bridge table): renders the hover snooze menu button using v1 presets (omitting Custom… until
// CustomSnoozeDialog lands in GOAT 2).
import type { EnvironmentId } from "@goat/contracts";
import type { TimestampFormat } from "@goat/contracts/settings";
import {
  pickSnoozePreset,
  resolveSnoozePresets,
  type SnoozePreset,
} from "@goat/client-runtime/state/thread-settled";

import { ClockIcon } from "../../../components/solar";
import { Menu, MenuItem, MenuPopup, MenuShortcut, MenuTrigger } from "../../../components/ui/menu";
import { toastManager } from "../../../components/ui/toast";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../../../components/ui/tooltip";
import { formatShortTimestamp } from "../../../timestampFormat";

/** A thread row's snooze button: resolves presets lazily when the menu opens. */
export function SnoozeMenuButton(props: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onSnooze: (preset: Pick<SnoozePreset, "snoozedUntil">) => void;
  timestampFormat: TimestampFormat;
  environmentId: EnvironmentId;
}) {
  const { open, onOpenChange, onSnooze, timestampFormat } = props;
  const formatTime = (date: Date) => formatShortTimestamp(date.toISOString(), timestampFormat);
  const presets = open ? resolveSnoozePresets(new Date(), { formatTime }) : [];
  return (
    <Menu open={open} onOpenChange={onOpenChange}>
      <Tooltip>
        <TooltipTrigger
          render={
            <MenuTrigger
              render={
                <button
                  type="button"
                  aria-label="Snooze thread"
                  onClick={(event) => event.stopPropagation()}
                  onDoubleClick={(event) => event.stopPropagation()}
                  className="inline-flex size-5 cursor-pointer items-center justify-center rounded-md bg-transparent text-muted-foreground hover:text-foreground"
                />
              }
            />
          }
        >
          <ClockIcon className="size-3.5" />
        </TooltipTrigger>
        <TooltipPopup>Snooze thread</TooltipPopup>
      </Tooltip>
      <MenuPopup side="bottom" align="end">
        {presets.map((preset) => (
          <MenuItem
            key={preset.id}
            onClick={(event) => {
              event.stopPropagation();
              const picked = pickSnoozePreset({
                shown: presets,
                id: preset.id,
                now: new Date(),
                formatTime,
              });
              if (picked) {
                onSnooze(picked);
              } else {
                toastManager.add({
                  type: "warning",
                  title: "Could not snooze thread",
                  description: "That snooze time has passed. Choose another time.",
                });
              }
            }}
          >
            {preset.label}
            <MenuShortcut>{preset.whenLabel}</MenuShortcut>
          </MenuItem>
        ))}
      </MenuPopup>
    </Menu>
  );
}
