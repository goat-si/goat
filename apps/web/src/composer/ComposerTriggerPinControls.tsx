import type { ReactNode } from "react";
import { PinIcon } from "../components/solar";
import { useWebT } from "../i18n/index.ts";
import { cn } from "../lib/utils";
import {
  COMPOSER_PINNED_SKILLS_MAX,
  togglePinnedSkill,
  useShowPinnedSkillChips,
} from "./pinnedSkills.ts";
import type { ComposerSkillTriggerItem } from "./composerSkillSlashSources.ts";

export interface SkillTriggerRowProps {
  readonly item: ComposerSkillTriggerItem;
  readonly flatIndex: number;
  readonly optionId: string;
  readonly isHighlighted: boolean;
  readonly setSize: number;
  readonly pin: "pinned" | "free" | "full";
  readonly onHighlightIndex: (index: number) => void;
  readonly onSelect: (item: ComposerSkillTriggerItem) => void;
  readonly children: ReactNode;
}

const keepEditorFocus = (event: { preventDefault: () => void }) => {
  event.preventDefault();
};

export function SkillTriggerRow({
  item,
  flatIndex,
  optionId,
  isHighlighted,
  setSize,
  pin,
  onHighlightIndex,
  onSelect,
  children,
}: SkillTriggerRowProps) {
  const t = useWebT();
  const pinLabel = pin === "pinned"
    ? t("composer.unpinSkill", { name: item.displayName })
    : t("composer.pinSkill", { name: item.displayName });

  return (
    <div
      data-composer-trigger-row={item.id}
      data-highlighted={isHighlighted ? "true" : undefined}
      className={cn(
        "group/row flex w-full items-center rounded-lg transition-colors duration-[90ms] ease-out hover:duration-0",
        isHighlighted
          ? "bg-accent text-accent-foreground"
          : "text-foreground hover:bg-accent/60",
      )}
      onMouseMove={() => {
        if (!isHighlighted) onHighlightIndex(flatIndex);
      }}
    >
      <button
        id={optionId}
        type="button"
        role="option"
        aria-selected={isHighlighted}
        aria-setsize={setSize}
        aria-posinset={flatIndex + 1}
        data-composer-item-id={item.id}
        data-composer-item-kind={item.kind}
        aria-keyshortcuts="Alt+P"
        aria-description={t("composer.pinShortcut", { shortcut: "Alt+P" })}
        data-skill-zone={item.zone}
        data-trigger-option-index={flatIndex}
        data-highlighted={isHighlighted ? "true" : undefined}
        className={cn(
          "flex min-w-0 flex-1 cursor-pointer items-center gap-2.5 py-1.5 ps-2.5 pe-1.5 text-left text-xs outline-none",
          item.zone === "other" && "opacity-80",
        )}
        onPointerDown={keepEditorFocus}
        onMouseDown={keepEditorFocus}
        onClick={() => onSelect(item)}
      >
        {children}
      </button>
      <button
        type="button"
        tabIndex={-1}
        data-skill-pin={item.id}
        data-pin-state={pin}
        aria-label={pinLabel}
        aria-pressed={pin === "pinned"}
        aria-disabled={pin === "full" || undefined}
        className={cn(
          "me-1 inline-flex size-6 shrink-0 items-center justify-center rounded-md outline-none transition-[background-color,color,opacity] duration-[90ms] ease-out hover:duration-0 focus-visible:opacity-100 focus-visible:ring-2 focus-visible:ring-ring",
          pin === "pinned"
            ? "cursor-pointer text-(--fg-primary) hover:bg-foreground/[0.08]"
            : pin === "full"
              ? "cursor-default text-muted-foreground opacity-0 group-hover/row:opacity-45 group-data-highlighted/row:opacity-45 pointer-coarse:opacity-45"
              : "cursor-pointer text-muted-foreground opacity-0 hover:bg-foreground/[0.08] hover:text-(--fg-primary) group-hover/row:opacity-100 group-data-highlighted/row:opacity-100 pointer-coarse:opacity-100",
        )}
        onPointerDown={keepEditorFocus}
        onMouseDown={keepEditorFocus}
        onClick={() => togglePinnedSkill(item)}
      >
        <PinIcon className={cn("size-3.5", pin === "pinned" && "[&_path]:fill-current")} aria-hidden="true" />
      </button>
    </div>
  );
}

export function TriggerGroupHeader({
  category,
  label,
}: {
  readonly category: string;
  readonly label: string;
}) {
  const t = useWebT();
  const showPinnedChips = useShowPinnedSkillChips();
  return (
    <div
      data-composer-trigger-group={category}
      className="flex items-center justify-between gap-2 px-2.5 pt-1.5 pb-1 text-xs font-medium tracking-wide text-muted-foreground uppercase"
    >
      <span>{label}</span>
      {category === "Pinned" && showPinnedChips ? (
        <span
          data-composer-pinned-hint=""
          className="shrink-0 font-normal normal-case tracking-normal text-muted-foreground"
        >
          {t("composer.pinnedComposerHint", { count: COMPOSER_PINNED_SKILLS_MAX })}
        </span>
      ) : null}
    </div>
  );
}

export function triggerGroupClassName(category: string, groupIndex: number, groupCount: number): string {
  return cn(
    "mb-1 last:mb-0",
    category === "Pinned" && groupIndex < groupCount - 1 && "border-b border-border/60 pb-1",
    category === "Other harnesses" && groupIndex > 0 && "mt-1 border-t border-border/60 pt-1",
  );
}
