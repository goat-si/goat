// Seam (adapted from GOAT v1 apps/web/src/components/sidebar/SidebarSnoozeMenuButton.tsx @916b5ccc1b2, MIT;
// docs/PROVENANCE.md bridge table): renders the hover snooze menu button backed by persisted snoozePresets
// (generalSnoozePrefs.ts) and v1's CustomSnoozeDialog.
import type { EnvironmentId } from "@goat/contracts";
import type { TimestampFormat } from "@goat/contracts/settings";
import {
  pickSnoozePreset,
  resolveSnoozePresets,
  type SnoozePreset,
} from "@goat/client-runtime/state/thread-settled";

import { requestCustomSnooze } from "../../../components/CustomSnoozeDialog";
import { ClockIcon } from "../../../components/solar";
import {
  Menu,
  MenuItem,
  MenuPopup,
  MenuSeparator,
  MenuShortcut,
  MenuTrigger,
} from "../../../components/ui/menu";
import { toastManager } from "../../../components/ui/toast";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../../../components/ui/tooltip";
import { formatShortTimestamp } from "../../../timestampFormat";
import { useSnoozeSettings } from "../../goat2/generalSnoozePrefs";
import { useWebT } from "../../../../i18n/index.ts";

/** A thread row's snooze button: resolves persisted presets lazily when the menu opens. */
export function SnoozeMenuButton(props: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onSnooze: (preset: Pick<SnoozePreset, "snoozedUntil">) => void;
  timestampFormat: TimestampFormat;
  environmentId: EnvironmentId;
}) {
  const { open, onOpenChange, onSnooze, timestampFormat } = props;
  const { snoozePresets } = useSnoozeSettings();
  const t = useWebT();
  const formatTime = (date: Date) => formatShortTimestamp(date.toISOString(), timestampFormat);
  const presets = open
    ? resolveSnoozePresets(new Date(), { presets: snoozePresets, formatTime })
    : [];
  return (
    <Menu open={open} onOpenChange={onOpenChange}>
      <Tooltip>
        <TooltipTrigger
          render={
            <MenuTrigger
              render={
                <button
                  type="button"
                  aria-label={t("sidebar.snooze.button")}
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
        <TooltipPopup>{t("sidebar.snooze.button")}</TooltipPopup>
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
                presets: snoozePresets,
                formatTime,
              });
              if (picked) {
                onSnooze(picked);
              } else {
                toastManager.add({
                  type: "warning",
                  title: t("sidebar.snooze.failedTitle"),
                  description: t("sidebar.snooze.passedDescription"),
                });
              }
            }}
          >
            {preset.label}
            <MenuShortcut>{preset.whenLabel}</MenuShortcut>
          </MenuItem>
        ))}
        {presets.length > 0 ? <MenuSeparator /> : null}
        <MenuItem
          onClick={async (event) => {
            event.stopPropagation();
            const choice = await requestCustomSnooze();
            if (choice) onSnooze(choice);
          }}
        >
          {t("sidebar.snooze.custom")}
        </MenuItem>
      </MenuPopup>
    </Menu>
  );
}
