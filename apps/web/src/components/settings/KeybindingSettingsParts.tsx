import { useGT } from "gt-react";
import type { KeybindingCommand } from "@goat2/contracts";
import type { ReactNode, RefObject } from "react";
import { MinusIcon, SearchIcon, TriangleAlertIcon } from "~/components/solar";
import { cn } from "../../lib/utils";
import { StatusPill } from "../../settings/projects/styles.tsx";
import { Skeleton } from "../ui/skeleton";
import type { KeybindingRow } from "./KeybindingsSettings.logic";
import { keybindingSearchAnchorId } from "./settingsSearch";
import { useKeybindingDisplayLabel } from "./useKeybindingDisplayLabel";
import { Button } from "../ui/button";
import { InputGroup, InputGroupAddon, InputGroupInput } from "../ui/input-group";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../ui/tooltip";
import { handleKeybindingsSearchEscape } from "./keybindingsSearchEscape";

export function keybindingAnchorIds(rows: ReadonlyArray<KeybindingRow>) {
  const ids = new Map<string, string>();
  const seen = new Set<KeybindingCommand>();
  for (const row of rows) {
    if (seen.has(row.command)) continue;
    seen.add(row.command);
    ids.set(row.id, keybindingSearchAnchorId(row.command));
  }
  return ids;
}

export function KeybindingsGroupsSkeleton() {
  return (
    <>
      <div aria-hidden className="space-y-2.5">
        <Skeleton shape="pill" className="h-3 w-24" />
        <Skeleton shape="card" className="h-96" />
      </div>
      <div aria-hidden className="space-y-2.5">
        <Skeleton shape="pill" className="h-3 w-24" />
        <Skeleton shape="card" className="h-72" />
      </div>
    </>
  );
}

export function KeybindingsSearchInput({
  query,
  onChange,
  inputRef,
}: {
  query: string;
  onChange: (next: string) => void;
  inputRef: RefObject<HTMLInputElement | null>;
}) {
  const gt = useGT();
  const label = gt("Search keybindings");
  return (
    <InputGroup className="min-w-0 basis-full **:[input]:h-9 sm:basis-0 sm:flex-1 sm:**:[input]:h-8">
      <InputGroupAddon>
        <SearchIcon aria-hidden className="size-3.5" />
      </InputGroupAddon>
      {/* Native search inputs clear on Escape even during IME composition. */}
      <InputGroupInput
        ref={inputRef}
        type="text"
        role="searchbox"
        enterKeyHint="search"
        value={query}
        onChange={(event) => onChange(event.currentTarget.value)}
        onKeyDown={(event) => handleKeybindingsSearchEscape(event, query, onChange)}
        placeholder={label}
        aria-label={label}
        size="sm"
      />
    </InputGroup>
  );
}

function WarningTooltipIcon({
  label,
  focusable = true,
  className,
  children,
}: {
  label: string;
  focusable?: boolean;
  className?: string | undefined;
  children: ReactNode;
}) {
  return (
    <Tooltip>
      <TooltipTrigger
        render={
          <span
            tabIndex={focusable ? 0 : undefined}
            aria-label={label}
            className={cn(
              "inline-flex size-5 shrink-0 items-center justify-center rounded-sm text-warning outline-none transition-colors hover:bg-warning/10 focus-visible:ring-3 focus-visible:ring-inset focus-visible:ring-warning/25",
              className,
            )}
          />
        }
      >
        <TriangleAlertIcon className="size-3.5" />
      </TooltipTrigger>
      <TooltipPopup side="top">{children}</TooltipPopup>
    </Tooltip>
  );
}

export function UnknownWhenVariableWarning({
  identifiers,
  focusable = true,
}: {
  identifiers: ReadonlyArray<string>;
  focusable?: boolean;
}) {
  const gt = useGT();
  if (identifiers.length === 0) return null;
  const label =
    identifiers.length === 1
      ? gt("Unknown condition: {condition}", { condition: identifiers[0] ?? "" })
      : gt("Unknown conditions: {conditions}", { conditions: identifiers.join(", ") });

  return (
    <WarningTooltipIcon label={label} focusable={focusable} className="size-4.5">
      {gt(
        "GOAT does not recognize this condition yet. It can still be saved, but it may not match unless the runtime provides it.",
      )}
    </WarningTooltipIcon>
  );
}

export function KeybindingConflictWarning({ labels }: { labels: ReadonlyArray<string> }) {
  const gt = useGT();
  if (labels.length === 0) return null;
  const commands = labels.slice(0, 3).join(", ");
  const description =
    labels.length > 3
      ? gt("Conflicts with {commands}, and more.", { commands })
      : gt("Conflicts with {commands}.", { commands });

  return (
    <WarningTooltipIcon label={description}>
      {description} {gt("The most recent matching binding wins when both conditions can apply.")}
    </WarningTooltipIcon>
  );
}

export function BrowserKeybindingNotice() {
  const gt = useGT();
  const message = gt(
    "The browser may claim some shortcuts first. The desktop app receives them all.",
  );
  return (
    <Tooltip>
      <TooltipTrigger
        delay={200}
        render={
          <Button size="icon-micro" variant="ghost-muted" aria-label={message}>
            <TriangleAlertIcon className="size-3.5 text-warning" />
          </Button>
        }
      />
      <TooltipPopup side="top" className="max-w-72">
        {message}
      </TooltipPopup>
    </Tooltip>
  );
}

function KeybindingSourceBadge({ source }: { source: KeybindingRow["source"] }) {
  const gt = useGT();
  if (source === "Default") return null;
  return (
    <StatusPill label={source === "Custom" ? gt("Custom") : gt("Project")} />
  );
}

export function KeybindingRowTitle({ row }: { row: KeybindingRow }) {
  const labelForCommand = useKeybindingDisplayLabel();
  return (
    <Tooltip>
      <TooltipTrigger render={<span className="flex items-center gap-2" />}>
        {labelForCommand(row.command)}
        <KeybindingSourceBadge source={row.source} />
      </TooltipTrigger>
      <TooltipPopup side="top">{row.command}</TooltipPopup>
    </Tooltip>
  );
}

export function WhenExpressionRemoveButton({
  label,
  className,
  onRemove,
}: {
  label: string;
  className?: string | undefined;
  onRemove: () => void;
}) {
  return (
    <Tooltip>
      <TooltipTrigger
        delay={200}
        render={
          <Button
            type="button"
            variant="ghost"
            size="icon-sm"
            className={cn("size-7", className)}
            aria-label={label}
            onClick={onRemove}
          />
        }
      >
        <MinusIcon aria-hidden className="size-3.5" />
      </TooltipTrigger>
      <TooltipPopup side="top">{label}</TooltipPopup>
    </Tooltip>
  );
}

/** The box around one level of a condition tree. */
export function WhenTreeFrame({
  kind,
  depth,
  children,
}: {
  kind: "not" | "group";
  depth: number;
  children: ReactNode;
}) {
  const nested = depth > 0;
  return (
    <div
      className={
        kind === "not"
          ? cn(
              "space-y-2 rounded-lg border border-border/70 bg-muted/20 p-2",
              nested && "border-border/50 bg-background/50",
            )
          : cn(
              "space-y-2 rounded-lg border border-border/60 bg-muted/10 p-2",
              nested && "border-border/70 bg-background/55",
            )
      }
    >
      {children}
    </div>
  );
}

/** One child of a tree level, with the line that joins it to its parent. */
export function WhenTreeBranch({ strong, children }: { strong: boolean; children: ReactNode }) {
  const line = strong ? "bg-border" : "bg-border/70";
  return (
    <div className="relative pl-4">
      <span className={cn("absolute top-0 bottom-0 left-1.5 w-px", line)} aria-hidden />
      <span className={cn("absolute top-4 left-1.5 h-px w-2.5", line)} aria-hidden />
      {children}
    </div>
  );
}

export function WhenBuilderFrame({ children }: { children: ReactNode }) {
  return <div className="w-[min(34rem,calc(100vw-2rem))] space-y-3">{children}</div>;
}

export function WhenParseErrorMask() {
  const gt = useGT();
  return (
    <div
      role="status"
      data-when-parse-error-mask=""
      className="flex min-h-[68px] items-center justify-center rounded-lg border border-destructive/30 bg-popover p-4 text-center text-xs text-destructive"
    >
      {gt("Fix the expression above to continue editing visually.")}
    </div>
  );
}

export function KeybindingPillButton({
  buttonRef,
  label,
  onClick,
  children,
}: {
  buttonRef: RefObject<HTMLButtonElement | null>;
  label: string;
  onClick: () => void;
  children: ReactNode;
}) {
  return (
    <button
      ref={buttonRef}
      type="button"
      onClick={onClick}
      aria-label={label}
      className="inline-flex h-8 cursor-pointer items-center rounded-md border border-transparent px-1.5 sm:h-7 outline-none transition-colors hover:border-border/70 hover:bg-accent focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-inset focus-visible:ring-ring/24 -mr-1.5"
    >
      {children}
    </button>
  );
}

/** Shows a row's menu while the row is hovered or focused, or the menu is open. */
export function KeybindingHoverSlot({ children }: { children: ReactNode }) {
  return (
    <span className="flex items-center opacity-0 transition-opacity group-focus-within/row:opacity-100 group-hover/row:opacity-100 has-data-popup-open:opacity-100 pointer-coarse:opacity-100">
      {children}
    </span>
  );
}
