// Named, collapsible thread sections inside a sidebar project (issue #5498), backed by the host's thread groups (P15-6).
// The rows are the sidebar's own (renderRow); a section's header folds it, renames it in place, moves it, deletes it
// (its threads go back to the project's list) and opens the Live Orchestration Board.
import { useState, type KeyboardEvent, type MouseEvent, type ReactNode } from "react";
import type { ContextMenuItem } from "@goat2/contracts";
import type { OrchestrationRequest, ThreadGroup } from "@goat2/contracts-rs";
import { ChevronRightIcon, Columns2Icon, EllipsisIcon, GitPullRequestArrowIcon } from "../components/solar/index.tsx";
import { showContextMenuFallback } from "../contextMenuFallback.ts";
import { confirmWithDialogFallback } from "../confirmDialog.ts";
import "../i18n/groups/orchestration.ts";
import { useWebT } from "../i18n/index.ts";
import { readCollapsedGroups, toggleCollapsedGroup } from "../features/orchestration/index.ts";
import { sectionTitle, type SectionCommandPort } from "./sectionMenu.ts";

export interface ThreadGroupSectionsProps {
  /**
   * The project's sections, each with the sidebar's own rows for the threads it holds and, of those, the rows a folded
   * section keeps showing (running, needs-you and the open thread), as a folded project does.
   */
  readonly sections: ReadonlyArray<{
    readonly group: ThreadGroup;
    readonly rows: ReadonlyArray<ReactNode>;
    readonly urgentRows: ReadonlyArray<ReactNode>;
    readonly openPrCount?: number;
  }>;
  /** Every group the host keeps, in sidebar order (moves renumber against it). */
  readonly groups: readonly ThreadGroup[];
  readonly port: SectionCommandPort;
  readonly onOpenBoard: (groupId: string) => void;
  readonly onError: (message: string) => void;
}

type SectionAction = "rename" | "move-up" | "move-down" | "board" | "delete";

export function ThreadGroupSections({ sections, groups, port, onOpenBoard, onError }: ThreadGroupSectionsProps) {
  const webT = useWebT();
  const [collapsed, setCollapsed] = useState<ReadonlySet<string>>(() => readCollapsedGroups());
  const [renaming, setRenaming] = useState<string | null>(null);
  if (sections.length === 0) return null;

  const change = (request: OrchestrationRequest) =>
    void port.changeOrchestration(request).then((answer) => {
      if (!answer.ok) onError(answer.error?.message ?? webT("orchestration.error.changeFailed"));
    });
  // A click folds or opens the section as this sidebar shows it; the other folds this device remembers are kept.
  const toggle = (groupId: string) => setCollapsed(toggleCollapsedGroup(collapsed, groupId));
  const openMenu = (group: ThreadGroup, event: MouseEvent<HTMLButtonElement>) => {
    // Up and down move past this project's neighbouring section (other projects' groups sit between them in the host's
    // order): the group takes that neighbour's place in the host's order.
    const at = sections.findIndex((s) => s.group.groupId === group.groupId);
    const neighbour = (delta: number) => sections[at + delta]?.group ?? null;
    const items: ContextMenuItem<SectionAction>[] = [
      { id: "board", label: webT("orchestration.section.openBoard") },
      { id: "rename", label: webT("orchestration.section.rename") },
      { id: "move-up", label: webT("orchestration.section.moveUp"), disabled: neighbour(-1) === null },
      { id: "move-down", label: webT("orchestration.section.moveDown"), disabled: neighbour(1) === null },
      { id: "delete", label: webT("orchestration.section.delete"), destructive: true, separatorBefore: true },
    ];
    const rect = event.currentTarget.getBoundingClientRect();
    void showContextMenuFallback(items, { x: rect.right || event.clientX, y: rect.bottom || event.clientY }).then(async (picked) => {
      if (picked === "board") onOpenBoard(group.groupId);
      else if (picked === "rename") setRenaming(group.groupId);
      else if (picked === "move-up" || picked === "move-down") {
        const target = neighbour(picked === "move-up" ? -1 : 1);
        const position = target ? groups.findIndex((g) => g.groupId === target.groupId) : -1;
        if (position >= 0) change({ op: "update_group", input: { groupId: group.groupId, position } });
      } else if (picked === "delete") {
        const ok = await confirmWithDialogFallback(webT("orchestration.section.deleteConfirm", { title: sectionTitle(group) }), { variant: "destructive" });
        if (ok) change({ op: "delete_group", input: { groupId: group.groupId, expectedRevision: group.revision } });
      }
    });
  };
  const commitRename = (group: ThreadGroup, value: string) => {
    setRenaming(null);
    if (value.trim() === (group.title ?? "").trim()) return;
    change({ op: "update_group", input: { groupId: group.groupId, title: value.trim(), expectedRevision: group.revision } });
  };

  return (
    <ul role="presentation" data-thread-sections="" className="flex flex-col gap-px pl-2">
      {sections.map(({ group, rows, urgentRows, openPrCount }) => {
        const open = !collapsed.has(group.groupId);
        const title = sectionTitle(group);
        return (
          <li key={group.groupId} data-thread-section={group.groupId} className="list-none">
            <div className="group/section-row mx-0.5 flex h-7 items-center gap-0.5 rounded-md pr-1 hover:bg-sidebar-accent">
              {renaming === group.groupId ? (
                <input
                  // The person asked to rename: the field takes the focus.
                  autoFocus
                  data-thread-section-rename={group.groupId}
                  aria-label={webT("orchestration.section.rename")}
                  defaultValue={group.title ?? ""}
                  maxLength={120}
                  onBlur={(event) => commitRename(group, event.currentTarget.value)}
                  onKeyDown={(event: KeyboardEvent<HTMLInputElement>) => {
                    if (event.nativeEvent.isComposing || event.keyCode === 229) return;
                    if (event.key === "Enter") commitRename(group, event.currentTarget.value);
                    else if (event.key === "Escape") setRenaming(null);
                  }}
                  className="h-6 min-w-0 flex-1 rounded-sm border border-border bg-background px-1.5 text-xs text-sidebar-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/70"
                />
              ) : (
                <button
                  type="button"
                  aria-expanded={open}
                  data-sidebar-unparent-target="" data-thread-section-toggle={group.groupId}
                  onClick={() => toggle(group.groupId)}
                  onDoubleClick={() => setRenaming(group.groupId)}
                  className="flex h-7 min-w-0 flex-1 cursor-pointer items-center gap-1.5 rounded-md px-1.5 text-left text-xs font-medium text-sidebar-muted-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/70"
                >
                  <ChevronRightIcon aria-hidden="true" className={"size-3 shrink-0 transition-transform duration-150 " + (open ? "rotate-90" : "")} />
                  <span className="min-w-0 flex-1 truncate">{title}</span>
                  {(openPrCount ?? 0) > 0 ? (
                    <span
                      data-thread-section-pr-count={openPrCount}
                      className="inline-flex shrink-0 items-center gap-0.5 rounded bg-sidebar-accent/70 px-1 py-0.5 text-[11px] leading-none tabular-nums text-sidebar-muted-foreground"
                    >
                      <GitPullRequestArrowIcon aria-hidden="true" className="size-3 shrink-0" />
                      <span aria-hidden="true">{openPrCount}</span>
                      <span className="sr-only">
                        {webT("orchestration.section.openPrCount", { count: openPrCount ?? 0 })}
                      </span>
                    </span>
                  ) : null}
                  <span className="shrink-0 tabular-nums">{rows.length}</span>
                </button>
              )}
              <button
                type="button"
                data-thread-section-board={group.groupId}
                aria-label={webT("orchestration.section.openBoardFor", { title })}
                onClick={() => onOpenBoard(group.groupId)}
                className="flex size-6 shrink-0 cursor-pointer items-center justify-center rounded-sm text-sidebar-muted-foreground opacity-0 transition-opacity hover:bg-background/80 hover:text-sidebar-foreground focus-visible:opacity-100 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/70 group-hover/section-row:opacity-100"
              >
                <Columns2Icon aria-hidden="true" className="size-3.5" />
              </button>
              <button
                type="button"
                data-thread-section-menu={group.groupId}
                aria-label={webT("orchestration.section.moreActionsFor", { title })}
                onClick={(event) => openMenu(group, event)}
                className="flex size-6 shrink-0 cursor-pointer items-center justify-center rounded-sm text-sidebar-muted-foreground hover:bg-background/80 hover:text-sidebar-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/70"
              >
                <EllipsisIcon aria-hidden="true" className="size-3.5" />
              </button>
            </div>
            {open ? (
              rows.length > 0 ? (
                <ul role="presentation" className="flex flex-col gap-px pl-2">
                  {rows}
                </ul>
              ) : (
                <p data-thread-section-empty={group.groupId} className="px-7 py-1 text-xs text-sidebar-muted-foreground">
                  {webT("orchestration.section.empty")}
                </p>
              )
            ) : urgentRows.length > 0 ? (
              <ul role="presentation" data-thread-section-urgent={group.groupId} className="flex flex-col gap-px pl-2">
                {urgentRows}
              </ul>
            ) : null}
          </li>
        );
      })}
    </ul>
  );
}
