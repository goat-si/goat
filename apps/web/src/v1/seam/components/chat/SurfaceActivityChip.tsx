// Monochrome live/completed 3-Use activity chip (Browser site, Computer app, Phone device/app)
// adhering to DESIGN.md FE-COLOR-RESTRAINT-01 and FE-TYPO-FLOOR-01 (>= 12px text-xs).
import { SurfaceUseIcon } from "../../../../components/icons/SurfaceUseIcons.tsx";
import { useWebT } from "../../../../i18n/index.ts";
import {
  surfaceActivityVerbKey,
  type SurfaceActivityChipItem,
} from "../../goat2/timeline/surfaceActivityChips.ts";

export function SurfaceActivityChip({
  chip,
}: {
  readonly chip: SurfaceActivityChipItem;
}) {
  const t = useWebT();
  const actionLabel =
    chip.actionKey !== null
      ? t(surfaceActivityVerbKey(chip.actionKey, chip.running))
      : null;

  return (
    <span
      data-screen-target-kind={chip.targetKind}
      data-screen-surface={chip.surface}
      data-screen-activity-state={chip.running ? "running" : "done"}
      {...(chip.bundleId ? { "data-screen-target-bundle-id": chip.bundleId } : {})}
      className="inline-flex max-w-[20rem] items-center gap-1.5 rounded-md border border-border/75 bg-muted/45 px-2 py-0.5 text-xs leading-4 text-foreground/90"
    >
      {chip.running ? (
        <span
          aria-hidden="true"
          data-screen-activity-live-dot=""
          className="size-1.5 shrink-0 rounded-full bg-foreground/75 motion-safe:animate-pulse"
        />
      ) : null}
      <SurfaceUseIcon
        surface={chip.surface}
        aria-hidden="true"
        className="size-3.5 shrink-0 text-muted-foreground"
      />
      <span className="min-w-0 truncate font-medium text-foreground/90">
        {chip.targetLabel}
      </span>
      {actionLabel !== null ? (
        <>
          <span aria-hidden="true" className="shrink-0 text-muted-foreground/60">
            ·
          </span>
          <span
            data-screen-activity-action={chip.actionKey ?? undefined}
            className="shrink-0 text-muted-foreground"
          >
            {actionLabel}
          </span>
        </>
      ) : null}
    </span>
  );
}
