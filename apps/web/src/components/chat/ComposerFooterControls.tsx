import { useGT, useMessages } from "gt-react";
import type { ProviderInteractionMode, RuntimeMode } from "@goat2/contracts";
import { CheckIcon, CodeIcon, PencilRulerIcon, PinIcon } from "~/components/solar";
import { memo } from "react";
import { cn } from "~/lib/utils";

import { Select, SelectItem, SelectPopup, SelectValue } from "../ui/select";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../ui/tooltip";
import { ComposerControl, ComposerControlIcon, ComposerSelectControl } from "./ComposerControl";
import { useComposerMenuProps } from "./composerEventScope";
import { runtimeModeConfig } from "./runtimeModeConfig";
import { useComposerMenuState } from "./useComposerMenuState";
import { createSkillChipAttrs } from "../../composer/composerChipNodes.tsx";
import type { ComposerEditorHandle } from "../../composer/ComposerPromptEditor.tsx";
import {
  editorHasSkillForHandle,
  removeSkillChipForHandle,
  useActivePinnedSkillMask,
} from "../../composer/composerSkillChipBridge.ts";
import { recordMentionPick } from "../../composer/mentionUsageStore.ts";
import { useShowPinnedSkillChips, type PinnedSkill } from "../../composer/pinnedSkills.ts";
import "../../i18n/groups/composerView.ts";
import { useWebT } from "../../i18n/index.ts";

export type RuntimeModeOption = { mode: RuntimeMode } & (typeof runtimeModeConfig)[RuntimeMode];
const supervisedRuntimeModeOption = {
  mode: "approval-required" as const,
  ...runtimeModeConfig["approval-required"],
};
export const ComposerFooterModeControls = memo(function ComposerFooterModeControls(props: {
  showInteractionModeToggle: boolean;
  interactionMode: ProviderInteractionMode;
  runtimeMode: RuntimeMode;
  runtimeModeOptions: ReadonlyArray<RuntimeModeOption>;
  size?: "sm" | "xs";
  hidden?: boolean;
  /** Composer controls v23: the permission control shows only its icon; the name stays for screen readers and the tooltip. */
  labelHidden?: boolean;
  onToggleInteractionMode: () => void;
  onRuntimeModeChange: (mode: RuntimeMode) => void;
}) {
  const t = useWebT();
  const m = useMessages();
  const gt = useGT();
  const size = props.size ?? "sm";
  const composerFloatingLayerProps = useComposerMenuProps();
  const [open, setOpen] = useComposerMenuState(props.hidden);
  const runtimeModeOption =
    props.runtimeModeOptions.find((option) => option.mode === props.runtimeMode) ??
    supervisedRuntimeModeOption;
  const RuntimeModeIcon = runtimeModeOption.icon;
  const interactionModeTooltip =
    props.interactionMode === "plan"
      ? t("composerView.planTooltip")
      : t("composerView.buildTooltip");

  const interactionModeToggle = props.showInteractionModeToggle ? (
    <Tooltip>
      <TooltipTrigger
        render={
          <ComposerControl
            size={size}
            className="shrink-0 whitespace-nowrap"
            aria-pressed={props.interactionMode === "plan"}
            type="button"
            onClick={props.onToggleInteractionMode}
            aria-label={interactionModeTooltip}
          />
        }
      >
        {props.interactionMode === "plan" ? (
          <ComposerControlIcon
            icon={PencilRulerIcon}
            size={size}
            className="text-current opacity-100"
          />
        ) : (
          <ComposerControlIcon icon={CodeIcon} size={size} />
        )}
        <span data-composer-control-label className="sr-only sm:not-sr-only">
          {props.interactionMode === "plan" ? t("composerView.plan") : t("composerView.build")}
        </span>
      </TooltipTrigger>
      <TooltipPopup side="top">{interactionModeTooltip}</TooltipPopup>
    </Tooltip>
  ) : null;
  const isFullAccess = props.runtimeMode === "full-access";

  return (
    <>
      <Tooltip>
        <Select
          open={open}
          onOpenChange={setOpen}
          value={props.runtimeMode}
          onValueChange={(value) => props.onRuntimeModeChange(value!)}
        >
          <TooltipTrigger
            render={
              <ComposerSelectControl
                data-composer-shortcut="composer.mode"
                size={size}
                aria-label={gt("Runtime mode")}
                showChevron={false}
                className={cn(
                  isFullAccess && "text-(--fg-primary)",
                  props.labelHidden && "px-1.5",
                )}
              />
            }
          >
            <ComposerControlIcon
              icon={RuntimeModeIcon}
              size={size}
              className={isFullAccess ? "text-current" : undefined}
            />
            <SelectValue data-composer-control-label className={props.labelHidden ? "sr-only" : undefined}>{m(runtimeModeOption.label)}</SelectValue>
          </TooltipTrigger>
          <SelectPopup alignItemWithTrigger={false} className="p-1" {...composerFloatingLayerProps}>
            {props.runtimeModeOptions.map((option) => {
              const OptionIcon = option.icon;
              const isSelected = option.mode === props.runtimeMode;
              return (
                <SelectItem
                  key={option.mode}
                  value={option.mode}
                  className="min-w-72 rounded-lg px-2.5 py-2"
                >
                  <div className="grid min-w-0 grid-cols-[16px_minmax(0,1fr)_16px] items-start gap-x-2.5">
                    <OptionIcon
                      aria-hidden="true"
                      className="mt-0.5 size-4 shrink-0 text-(--fg-muted)"
                    />
                    <div className="grid min-w-0 gap-0.5">
                      <span className="text-[13px] font-semibold leading-[18px] text-(--fg-primary)">
                        {m(option.label)}
                      </span>
                      <span className="text-[12px] leading-[1.4] text-(--fg-muted)">
                        {m(option.description)}
                      </span>
                    </div>
                    <CheckIcon
                      aria-hidden="true"
                      className={cn(
                        "mt-0.5 size-4 shrink-0 text-(--fg-primary)",
                        !isSelected && "invisible",
                      )}
                    />
                  </div>
                </SelectItem>
              );
            })}
          </SelectPopup>
        </Select>
        <TooltipPopup side="top">{m(runtimeModeOption.description)}</TooltipPopup>
      </Tooltip>

      {interactionModeToggle}
    </>
  );
});

/** Narrow composers progressively drop chips while keeping pinned skills at the top of the slash menu. */
export function ComposerPinnedSkillChips({
  skills,
  editorRef,
}: {
  readonly skills: ReadonlyArray<PinnedSkill>;
  readonly editorRef: { readonly current: ComposerEditorHandle | null };
}) {
  const t = useWebT();
  const showChips = useShowPinnedSkillChips();
  const visible = showChips && skills.length > 0;
  const chipAttrs = skills.map((skill) => createSkillChipAttrs(skill.name, skill.label));
  const activeMask = useActivePinnedSkillMask(
    editorRef,
    chipAttrs.map((attrs) => attrs.source),
    visible,
  );
  if (!visible) return null;
  return (
    <div
      role="group"
      aria-label={t("composer.pinnedSkills")}
      data-pinned-skills=""
      className="-order-2 ms-1 flex min-w-0 items-center gap-0.5 overflow-hidden @max-[560px]/composer-surface:hidden @max-[660px]/composer-surface:[&>[data-pinned-skill]:nth-child(n+3)]:hidden"
    >
      {skills.map((skill, index) => {
        const attrs = chipAttrs[index];
        if (!attrs) return null;
        const active = activeMask.charAt(index) === "1";
        const actionLabel = active
          ? t("composer.removePinnedSkill", { name: skill.label })
          : t("composer.insertPinnedSkill", { name: skill.label });
        return (
          <Tooltip key={skill.id}>
            <TooltipTrigger
              render={
                <ComposerControl
                  size="sm"
                  type="button"
                  aria-pressed={active}
                  aria-label={actionLabel}
                  data-pinned-skill={skill.name}
                  data-pinned-skill-active={active ? "true" : undefined}
                  className="min-w-0 max-w-32 shrink aria-pressed:bg-(--raised-row-selected) aria-pressed:text-(--fg-primary) aria-pressed:hover:bg-(--raised-row-selected)"
                  // Keep the caret where the skill goes.
                  onMouseDown={(event) => event.preventDefault()}
                  onClick={() => {
                    const editor = editorRef.current;
                    if (!editor) return;
                    if (editorHasSkillForHandle(editor, attrs.source)) {
                      if (!removeSkillChipForHandle(editor, attrs.source)) editor.focus();
                    } else {
                      recordMentionPick(skill.id, "");
                      editor.insertChips([{ type: "composer-skill", attrs }]);
                    }
                  }}
                />
              }
            >
              <ComposerControlIcon
                icon={PinIcon}
                size="sm"
                className={cn("size-3.5", active && "text-(--fg-primary) [&_path]:fill-current")}
              />
              <span className="min-w-0 truncate">{skill.label}</span>
            </TooltipTrigger>
            <TooltipPopup side="top">{actionLabel}</TooltipPopup>
          </Tooltip>
        );
      })}
    </div>
  );
}
