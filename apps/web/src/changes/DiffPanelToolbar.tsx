// GOAT 2: the Diff panel's tools. One toolbar grammar: every control is a 28px ghost square in a fixed slot, grouped as
// actions | layout | view options. A control with nothing to act on stays in its slot, disabled, so the strip never
// reflows. In a narrow panel the last tools move, in the same order, into a menu at the end of the strip
// (diffToolbarLayout.ts decides from the row's width and the scope, never from what the diff holds).
import { Fragment, type ReactNode, type Ref, useState } from "react";

import {
  CheckIcon,
  ChevronsDownUpIcon,
  ChevronsUpDownIcon,
  Columns2Icon,
  EllipsisIcon,
  FlaskConicalIcon,
  FolderTreeIcon,
  PilcrowIcon,
  Rows3Icon,
  TextWrapIcon,
} from "~/components/solar";
import { observeResize } from "~/lib/observeResize";
import { useWebT } from "~/timeline/webI18n";

import { Button } from "../components/ui/button";
import {
  Menu,
  MenuCheckboxItem,
  MenuItem,
  MenuPopup,
  MenuRadioGroup,
  MenuRadioItem,
  MenuRadioItemIndicator,
  MenuSeparator,
  MenuTrigger,
} from "../components/ui/menu";
import { RefreshIcon } from "../components/ui/refresh-icon";
import { Separator } from "../components/ui/separator";
import { Toggle, ToggleGroup } from "../components/ui/toggle-group";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../components/ui/tooltip";
import {
  DIFF_TOOL_SLOTS,
  type DiffToolSlot,
  type DiffToolbarLayout,
  type DiffToolbarRoom,
  diffToolbarLayout,
} from "./diffToolbarLayout";

/** Measures the row the toolbar shares with the scope and its branch names. The ref goes on the toolbar. */
export function useDiffToolbarLayout(comparison: boolean): {
  readonly layout: DiffToolbarLayout;
  readonly toolbarRef: Ref<HTMLDivElement>;
} {
  const [measured, setMeasured] = useState<DiffToolbarRoom>({ room: 0, control: 0, rem: 0 });
  const [toolbarRef] = useState(() => (strip: HTMLDivElement | null) => {
    const row = strip?.parentElement;
    if (!strip || !row) return;
    // Runs before paint, so the strip never shows a layout the row has no room for.
    const measure = () => {
      const style = getComputedStyle(row);
      const next: DiffToolbarRoom = {
        room:
          row.clientWidth - (parseFloat(style.paddingLeft) || 0) - (parseFloat(style.paddingRight) || 0),
        control: strip.querySelector("button")?.offsetWidth ?? 0,
        rem: parseFloat(getComputedStyle(document.documentElement).fontSize),
      };
      // The Diff panel is large: a width that gives the same layouts keeps the old measurement and renders nothing.
      setMeasured((current) =>
        [true, false].every((names) =>
          sameLayout(diffToolbarLayout(current, names), diffToolbarLayout(next, names)),
        )
          ? current
          : next,
      );
    };
    measure();
    // The strip too: a new interface font size changes the tools and leaves the row's width alone.
    return observeResize([row, strip], measure);
  });
  return { layout: diffToolbarLayout(measured, comparison), toolbarRef };
}

function sameLayout(a: DiffToolbarLayout, b: DiffToolbarLayout): boolean {
  return (
    a.toolCount === b.toolCount &&
    a.comparisonStat === b.comparisonStat &&
    a.comparisonHead === b.comparisonHead
  );
}

export type DiffLayoutChoice = "stacked" | "split";

interface DiffPanelToolbarProps {
  readonly ref: Ref<HTMLDivElement>;
  readonly toolCount: number;
  /** The line counts, before the tools or at the end of the menu. */
  readonly stat: ReactNode;
  readonly statInMenu: boolean;
  readonly canRefresh: boolean;
  readonly refreshing: boolean;
  readonly onRefresh: () => void;
  readonly hasFiles: boolean;
  readonly allCollapsed: boolean;
  readonly onToggleCollapsed: () => void;
  readonly diffLayout: DiffLayoutChoice;
  readonly onDiffLayoutChange: (layout: DiffLayoutChoice) => void;
  readonly wordWrap: boolean;
  readonly onWordWrapChange: (on: boolean) => void;
  readonly ignoreWhitespace: boolean;
  readonly onIgnoreWhitespaceChange: (on: boolean) => void;
  readonly testFileCount: number;
  readonly hideTestFiles: boolean;
  readonly onHideTestFilesChange: (on: boolean) => void;
  readonly fileTreeOpen: boolean;
  readonly onFileTreeOpenChange: (open: boolean) => void;
}

interface ActionTool {
  readonly slot: DiffToolSlot;
  readonly icon: ReactNode;
  readonly label: string;
  readonly tooltip: string;
  readonly disabled: boolean;
  readonly run: () => void;
}

interface LayoutTool {
  readonly slot: DiffLayoutChoice;
  readonly icon: ReactNode;
  readonly label: string;
}

interface ViewTool {
  readonly slot: DiffToolSlot;
  readonly icon: ReactNode;
  readonly label: string;
  readonly tooltip: string;
  /** The tool's name while it is off. A menu row keeps it and marks "on" with its check. */
  readonly menuLabel: string;
  readonly disabled: boolean;
  readonly pressed: boolean;
  readonly change: (pressed: boolean) => void;
}

export function DiffPanelToolbar({ ref, ...props }: DiffPanelToolbarProps) {
  const t = useWebT();
  const inStrip = (tool: { readonly slot: DiffToolSlot }) =>
    DIFF_TOOL_SLOTS.indexOf(tool.slot) < props.toolCount;
  const inMenu = (tool: { readonly slot: DiffToolSlot }) => !inStrip(tool);

  const collapseLabel = props.allCollapsed
    ? t("changes.panel.expandAll")
    : t("changes.panel.collapseAll");
  const actions: readonly ActionTool[] = [
    {
      slot: "refresh",
      icon: <RefreshIcon size="sm" refreshing={props.refreshing} />,
      label: props.refreshing ? t("changes.panel.refreshing") : t("changes.panel.refresh"),
      tooltip: props.refreshing ? t("changes.panel.refreshingTooltip") : t("changes.panel.refresh"),
      disabled: !props.canRefresh,
      run: props.onRefresh,
    },
    {
      slot: "collapse",
      icon: props.allCollapsed ? (
        <ChevronsUpDownIcon className="size-3.5" />
      ) : (
        <ChevronsDownUpIcon className="size-3.5" />
      ),
      label: collapseLabel,
      tooltip: collapseLabel,
      disabled: !props.hasFiles,
      run: props.onToggleCollapsed,
    },
  ];
  const layouts: readonly LayoutTool[] = [
    {
      slot: "stacked",
      icon: <Rows3Icon className="size-3.5" />,
      label: t("changes.panel.layoutStacked"),
    },
    {
      slot: "split",
      icon: <Columns2Icon className="size-3.5" />,
      label: t("changes.panel.layoutSplit"),
    },
  ];
  const whitespaceLabel = props.ignoreWhitespace
    ? t("changes.panel.whitespaceShow")
    : t("changes.panel.whitespaceHide");
  const treeLabel = props.fileTreeOpen ? t("changes.panel.treeHide") : t("changes.panel.treeShow");
  const views: readonly ViewTool[] = [
    {
      slot: "wrap",
      icon: <TextWrapIcon className="size-3.5" />,
      label: props.wordWrap ? t("changes.panel.wrapOffAria") : t("changes.panel.wrapOnAria"),
      tooltip: props.wordWrap ? t("changes.panel.wrapOff") : t("changes.panel.wrapOn"),
      menuLabel: t("changes.panel.wrapOnAria"),
      disabled: false,
      pressed: props.wordWrap,
      change: props.onWordWrapChange,
    },
    {
      slot: "whitespace",
      icon: <PilcrowIcon className="size-3.5" />,
      label: whitespaceLabel,
      tooltip: whitespaceLabel,
      menuLabel: t("changes.panel.whitespaceHide"),
      disabled: false,
      pressed: props.ignoreWhitespace,
      change: props.onIgnoreWhitespaceChange,
    },
    {
      slot: "tests",
      icon: <FlaskConicalIcon className="size-3.5" />,
      label: t("changes.panel.testHide"),
      tooltip:
        props.hideTestFiles && props.testFileCount > 0
          ? t(
              props.testFileCount === 1
                ? "changes.panel.testShowOne"
                : "changes.panel.testShowOther",
              { count: props.testFileCount },
            )
          : t("changes.panel.testHide"),
      menuLabel: t("changes.panel.testHide"),
      disabled: props.testFileCount === 0,
      pressed: props.hideTestFiles,
      change: props.onHideTestFilesChange,
    },
    {
      slot: "tree",
      icon: <FolderTreeIcon className="size-3.5" />,
      label: treeLabel,
      tooltip: treeLabel,
      menuLabel: t("changes.panel.treeShow"),
      disabled: !props.hasFiles,
      pressed: props.fileTreeOpen,
      change: props.onFileTreeOpenChange,
    },
  ];
  const chooseLayout = (value: unknown) => {
    if (value === "stacked" || value === "split") props.onDiffLayoutChange(value);
  };

  const strip = [
    { key: "actions", tools: actions.filter(inStrip).map((tool) => (
      <Tooltip key={tool.slot}>
        <TooltipTrigger
          render={
            <Button
              type="button"
              size="icon-sm"
              variant="ghost"
              disabled={tool.disabled}
              data-diff-toolbar-slot={tool.slot}
              aria-label={tool.label}
              onClick={tool.run}
            />
          }
        >
          {tool.icon}
        </TooltipTrigger>
        <TooltipPopup side="top">{tool.tooltip}</TooltipPopup>
      </Tooltip>
    )) },
    { key: "layout", tools: layouts.some(inStrip) ? [
      <ToggleGroup
        key="layout"
        aria-label={t("changes.panel.layoutLabel")}
        className="shrink-0 gap-1"
        variant="default"
        value={[props.diffLayout]}
        onValueChange={(value) => chooseLayout(value[0])}
      >
        {layouts.map((tool) => (
          <Toggle
            key={tool.slot}
            aria-label={tool.label}
            value={tool.slot}
            variant="ghost"
            size="sm"
            data-diff-toolbar-slot={tool.slot}
          >
            {tool.icon}
          </Toggle>
        ))}
      </ToggleGroup>,
    ] : [] },
    { key: "view", tools: views.filter(inStrip).map((tool) => (
      <Tooltip key={tool.slot}>
        <TooltipTrigger
          render={
            <Toggle
              aria-label={tool.label}
              variant="ghost"
              size="sm"
              disabled={tool.disabled}
              className="disabled:opacity-64"
              data-diff-toolbar-slot={tool.slot}
              pressed={tool.pressed}
              onPressedChange={(pressed) => tool.change(Boolean(pressed))}
            />
          }
        >
          {tool.icon}
        </TooltipTrigger>
        <TooltipPopup side="top">{tool.tooltip}</TooltipPopup>
      </Tooltip>
    )) },
  ].filter((group) => group.tools.length > 0);

  // Every row's name starts after the check gutter, so a column of names reads straight down.
  const menu = [
    { key: "actions", rows: actions.filter(inMenu).map((tool) => (
      <MenuItem
        key={tool.slot}
        inset
        disabled={tool.disabled}
        data-diff-toolbar-item={tool.slot}
        onClick={tool.run}
      >
        {tool.label}
      </MenuItem>
    )) },
    { key: "layout", rows: layouts.some(inMenu) ? [
      <MenuRadioGroup
        key="layout"
        aria-label={t("changes.panel.layoutLabel")}
        value={props.diffLayout}
        onValueChange={chooseLayout}
      >
        {layouts.map((tool) => (
          <MenuRadioItem
            key={tool.slot}
            value={tool.slot}
            // The check marks the chosen layout as it marks the view options below; the tint is the highlight's alone.
            className="relative ps-8 data-checked:not-data-highlighted:bg-transparent"
            data-diff-toolbar-item={tool.slot}
          >
            <MenuRadioItemIndicator className="absolute inset-y-0 start-2.5 items-center">
              <CheckIcon />
            </MenuRadioItemIndicator>
            {tool.label}
          </MenuRadioItem>
        ))}
      </MenuRadioGroup>,
    ] : [] },
    { key: "view", rows: views.filter(inMenu).map((tool) => (
      <MenuCheckboxItem
        key={tool.slot}
        checked={tool.pressed}
        disabled={tool.disabled}
        data-diff-toolbar-item={tool.slot}
        onCheckedChange={tool.change}
      >
        {tool.menuLabel}
      </MenuCheckboxItem>
    )) },
  ].filter((group) => group.rows.length > 0);

  return (
    <div
      ref={ref}
      className="flex shrink-0 items-center gap-1 [-webkit-app-region:no-drag]"
      data-diff-toolbar=""
    >
      {props.statInMenu ? null : props.stat}
      {strip.map((group, index) => (
        <Fragment key={group.key}>
          {index > 0 ? <Separator orientation="vertical" className="mx-0.5 h-4" /> : null}
          {group.tools}
        </Fragment>
      ))}
      {menu.length > 0 ? (
        <Menu>
          <Tooltip>
            <TooltipTrigger
              render={
                <MenuTrigger
                  render={
                    <Button
                      type="button"
                      size="icon-sm"
                      variant="ghost"
                      data-diff-toolbar-more=""
                      aria-label={t("changes.panel.moreTools")}
                    />
                  }
                />
              }
            >
              <EllipsisIcon className="size-3.5" />
            </TooltipTrigger>
            <TooltipPopup side="top">{t("changes.panel.moreTools")}</TooltipPopup>
          </Tooltip>
          <MenuPopup align="end" data-diff-toolbar-menu="">
            {menu.map((group, index) => (
              <Fragment key={group.key}>
                {index > 0 ? <MenuSeparator /> : null}
                {group.rows}
              </Fragment>
            ))}
            {props.statInMenu && props.stat ? (
              <>
                <MenuSeparator />
                <div className="flex min-h-7 items-center ps-8 pe-2">{props.stat}</div>
              </>
            ) : null}
          </MenuPopup>
        </Menu>
      ) : null}
    </div>
  );
}
