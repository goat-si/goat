import { cardProjectLabel } from "@goat2/contracts-rs";
import { useRef, useState, type ComponentProps, type MouseEvent, type ReactNode } from "react";
import type { EnvironmentThreadShell } from "@goat2/client/runtime/state/models";
import type { ContextMenuItem } from "@goat2/contracts";
import type { SidebarThreadSortOrder } from "@goat2/contracts/settings";
import { ProviderInstanceIcon } from "../components/chat/ProviderInstanceIcon.tsx";
import { resolveSidebarProviderEntry } from "../components/chat/providerIconUtils.ts";
import type { SidebarProviderEntry, ThreadRenameInput } from "../components/sidebar/SidebarThreadRow.tsx";
import type { SidebarChildAttention } from "../components/Sidebar.logic.ts";
import {
  ChevronRightIcon, ChevronsDownUpIcon, ChevronsUpDownIcon, EllipsisIcon, EyeIcon, EyeOffIcon, PlusIcon, Rows3Icon,
} from "../components/solar/index.tsx";
import { Button } from "../components/ui/button.tsx";
import { Dialog, DialogAction, DialogFooter, DialogHeader, DialogPopup, DialogTitle } from "../components/ui/dialog.tsx";
import { Input } from "../components/ui/input.tsx";
import { Kbd } from "../components/ui/kbd.tsx";
import { confirmWithDialogFallback } from "../confirmDialog.ts";
import { showContextMenuFallback } from "../contextMenuFallback.ts";
import { useClientSettings } from "../hooks/useSettings.ts";
import { cn } from "../lib/utils.ts";
import { shortcutLabelForCommand } from "../keybindings.ts";
import { useResolvedKeybindings } from "../keybindingsStore.ts";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../components/ui/tooltip.tsx";
import { useImeSafeFormProps } from "../ui-state/imeForm.ts";
import { threadKey } from "../host/threadIdentity.ts";
import "../i18n/groups/orchestration.ts";
import { useWebT } from "../i18n/index.ts";
import type { Goat2SidebarCard } from "./cardShell.ts";
import { pageButtonClass } from "./sidebarPaging.tsx";
import { compareSettledSidebarThreads, settledSidebarTimestamp } from "./sidebarProjects.ts";
import { TopSectionRowStatus } from "./TopSectionRowStatus.tsx";
import { changeTopSections, type TopSection, type TopSections } from "./topSections.ts";

export interface TopSectionDialogProps {
  member?: string;
  section?: TopSection;
  close: () => void;
}

export function TopSectionDialog({ member, section, close }: TopSectionDialogProps) {
  const t = useWebT();
  const [title, setTitle] = useState(section?.title ?? "");
  const imeForm = useImeSafeFormProps();
  const input = useRef<HTMLInputElement>(null);
  const label = section ? t("orchestration.section.rename") : t("sidebar.sections.new");
  return (
    <Dialog open onOpenChange={open => { if (!open) close(); }}>
      <DialogPopup initialFocus={input} className="max-w-sm">
        <form {...imeForm} onSubmit={event => {
          event.preventDefault();
          if (!title.trim()) return;
          changeTopSections(section ? { type: "rename", id: section.id, title } : { type: "create", title, member });
          close();
        }}>
          <DialogHeader>
            <DialogTitle>{label}</DialogTitle>
            <Input ref={input} data-top-name="" aria-label={label} maxLength={120} value={title}
              onChange={event => setTitle(event.currentTarget.value)} />
          </DialogHeader>
          <DialogFooter>
            <Button type="button" variant="outline" onClick={close}>{t("confirmDialog.cancel")}</Button>
            <DialogAction type="submit" disabled={!title.trim()}>{t("sidebar.sections.save")}</DialogAction>
          </DialogFooter>
        </form>
      </DialogPopup>
    </Dialog>
  );
}

export interface ShortcutActions {
  providers: ReadonlyMap<string, SidebarProviderEntry>;
  projectName: (thread: EnvironmentThreadShell, card: Goat2SidebarCard) => string | null;
  open: (id: string) => void;
  /** The row menu, opened from a section row: Rename edits the title on this row (#6109). */
  menu: (key: string, position: { x: number; y: number }, from: "section") => void;
  /** A delegated child's pending approval or question, lifted onto its owner as on the project rows. */
  childAttention?: (key: string) => SidebarChildAttention | undefined;
  /** A rename started from a section row (the project list keeps its own). */
  renaming?: { readonly key: string; readonly title: string } | null;
  rename?: {
    change: (title: string) => void;
    commit: (thread: EnvironmentThreadShell, title: string) => void;
    cancel: () => void;
    /** The project rows' rename field, handed in so this deferred list adds no chunk split. */
    Input: (props: ComponentProps<typeof ThreadRenameInput>) => ReactNode;
  };
}

interface Props {
  state: TopSections;
  threads: readonly EnvironmentThreadShell[];
  keyOf: (thread: EnvironmentThreadShell) => string;
  cardByKey: ReadonlyMap<string, Goat2SidebarCard>;
  actions: ShortcutActions | undefined;
  active: string | null;
  /** The sidebar's thread sort (Recent activity or Creation date): rows inside each section follow it (#6198). */
  sortOrder: SidebarThreadSortOrder;
  /** + on a section header: a new thread that joins this section once it starts (#6109). */
  onNewThread?: ((section: TopSection) => void) | undefined;
}
const iconButton = "flex size-6 shrink-0 cursor-pointer items-center justify-center rounded-sm text-sidebar-muted-foreground hover:bg-sidebar-accent hover:text-sidebar-foreground focus-visible:ring-2 focus-visible:ring-ring";

export function TopSectionList({ state, threads, keyOf, cardByKey, actions, active, sortOrder, onNewThread }: Props) {
  const t = useWebT();
  const [editing, setEditing] = useState<TopSection | null | undefined>(undefined);
  const limit = useClientSettings(s => s.sidebarSectionThreadPreviewCount);
  const rows = new Map<string, { card: Goat2SidebarCard; thread: EnvironmentThreadShell }>();
  if (state.sections.length) {
    const wanted = new Set(state.sections.flatMap(section => section.members));
    for (const thread of threads) {
      const card = cardByKey.get(keyOf(thread));
      if (!card) continue;
      const id = threadKey(card.id, card.machine);
      if (wanted.has(id)) rows.set(id, { card, thread });
    }
  }
  // #6198: a section's rows follow the sidebar's thread sort with the project rows' timestamps and tie-breaks, so the
  // thread that just ran rises to the top of its section. The sections keep the order the person gave them.
  const present = (section: TopSection) => section.members
    .flatMap(id => {
      const row = rows.get(id);
      return row ? [{ id, thread: row.thread, at: settledSidebarTimestamp(row.thread, row.card, sortOrder) }] : [];
    })
    .sort((a, b) => compareSettledSidebarThreads(a.thread, a.at, b.thread, b.at))
    .map(entry => entry.id);
  async function menu(event: MouseEvent<HTMLButtonElement>, section: TopSection, index: number) {
    const rect = event.currentTarget.getBoundingClientRect();
    const items: ContextMenuItem[] = [
      { id: "rename", label: t("orchestration.section.rename") },
      { id: "up", label: t("orchestration.section.moveUp"), disabled: index === 0 },
      { id: "down", label: t("orchestration.section.moveDown"), disabled: index === state.sections.length - 1 },
      { id: "delete", label: t("orchestration.section.delete"), destructive: true, separatorBefore: true },
    ];
    const picked = await showContextMenuFallback(items, { x: rect.right, y: rect.bottom });
    const id = section.id;
    if (picked === "rename") setEditing(section);
    if (picked === "up" || picked === "down") changeTopSections({ type: "move", id, delta: picked === "up" ? -1 : 1 });
    if (picked === "delete" && await confirmWithDialogFallback(t("sidebar.sections.delete", { title: section.title }), { variant: "destructive" })) {
      changeTopSections({ type: "delete", id });
    }
  }
  /** #7555: like a project, a section keeps the open thread and those waiting on the person past its limit. Running
   * threads do count toward it: many run at once, and a section listing them all is what the limit is for. */
  function keptPastLimit(id: string) {
    const row = rows.get(id);
    return id === active || (row !== undefined
      && (row.card.status === "needs_you" || row.card.needsYou !== null || actions?.childAttention?.(keyOf(row.thread)) !== undefined));
  }
  function shortcut(id: string) {
    const row = rows.get(id);
    if (!row) return null;
    return <SectionRow key={id} id={id} thread={row.thread} card={row.card} keyOf={keyOf} actions={actions}
      active={active === id} compact={state.compact} />;
  }
  const visibility = t("sidebar.sections.hide");
  const compact = t("sidebar.sections.compact");
  // #7001: the Projects row's rule. One open section is enough to offer Collapse all; once all are folded it is Expand all.
  const allCollapsed = state.sections.every(section => section.collapsed);
  const toggleAll = t(allCollapsed ? "orchestration.sections.expandAll" : "orchestration.sections.collapseAll");
  const toggleAllShortcut = shortcutLabelForCommand(useResolvedKeybindings(), "sidebar.toggleSections");
  function foldAll() {
    // The shortcut can press this while a section row has focus. The row goes away, so its section's header takes focus.
    const rows = allCollapsed ? null : document.activeElement?.closest("[data-top-section] > ul");
    rows?.parentElement?.querySelector<HTMLElement>("[data-top-toggle]")?.focus({ preventScroll: true });
    changeTopSections({ type: "collapseAll", collapsed: !allCollapsed });
  }
  return (
    <>
      <li className="mx-0.5 flex h-8 list-none items-center justify-between pr-1">
        <button type="button" data-top-new="" onClick={() => setEditing(null)}
          className="flex h-7 min-w-0 cursor-pointer items-center gap-1.5 rounded-md px-2 text-xs font-medium text-sidebar-muted-foreground hover:bg-sidebar-accent hover:text-sidebar-foreground">
          <PlusIcon className="size-3.5 shrink-0" /><span className="truncate">{t("sidebar.sections.new")}</span>
        </button>
        {state.sections.length > 0 ? <span className="flex items-center">
          {/* First, so the two buttons after it stay where they are when a second section brings this one in. */}
          {state.sections.length > 1 ? <Tooltip>
            <TooltipTrigger render={<button type="button" data-top-toggle-all={allCollapsed ? "expand" : "collapse"} aria-label={toggleAll}
              className={iconButton} onClick={foldAll}>
              {allCollapsed ? <ChevronsUpDownIcon className="size-3.5" /> : <ChevronsDownUpIcon className="size-3.5" />}
            </button>} />
            <TooltipPopup side="top">
              <span className="inline-flex items-center gap-2">{toggleAll}{toggleAllShortcut
                ? <Kbd className="h-4 min-w-4 px-1 text-2xs tabular-nums">{toggleAllShortcut}</Kbd> : null}</span>
            </TooltipPopup>
          </Tooltip> : null}
          <Tooltip>
            <TooltipTrigger render={<button type="button" data-top-compact="" aria-label={compact}
              className={iconButton} aria-pressed={state.compact} onClick={() => changeTopSections({ type: "compact" })}>
              <Rows3Icon className="size-3.5" />
            </button>} />
            <TooltipPopup side="right">{compact}</TooltipPopup>
          </Tooltip>
          <Tooltip>
            <TooltipTrigger render={<button type="button" data-top-visibility="" aria-label={visibility}
              className={iconButton} aria-pressed={state.hideInProjects} onClick={() => changeTopSections({ type: "visibility" })}>
              {state.hideInProjects ? <EyeOffIcon className="size-3.5" /> : <EyeIcon className="size-3.5" />}
            </button>} />
            <TooltipPopup side="right">{visibility}</TooltipPopup>
          </Tooltip>
        </span> : null}
      </li>
      {state.sections.map((section, index) => {
        const members = present(section);
        const short = limit ? members.filter((id, at) => at < limit || keptPastLimit(id)) : members;
        const hidden = members.length - short.length;
        return (
          <li key={section.id} data-top-section={section.id} className="min-w-0 list-none">
            <div className="mx-0.5 flex h-8 items-center rounded-md pr-1 hover:bg-sidebar-accent">
              <button type="button" data-sidebar-unparent-target="" data-top-toggle="" aria-expanded={!section.collapsed}
                className="flex h-7 min-w-0 flex-1 cursor-pointer items-center gap-1.5 rounded-md px-2 text-left text-sm font-medium text-sidebar-foreground"
                onClick={() => changeTopSections({ type: "collapse", id: section.id })}>
                <ChevronRightIcon className={"size-3 shrink-0 " + (section.collapsed ? "" : "rotate-90")} />
                <span className="flex-1 truncate">{section.title}</span>
                <span className="text-xs tabular-nums text-sidebar-muted-foreground">{members.length}</span>
              </button>
              {onNewThread ? <Tooltip>
                <TooltipTrigger render={<button type="button" data-top-new-thread="" className={iconButton}
                  aria-label={t("sidebar.sections.newThread", { title: section.title })} onClick={() => onNewThread(section)}>
                  <PlusIcon className="size-3.5" />
                </button>} />
                <TooltipPopup side="right">{t("sidebar.sections.newThread", { title: section.title })}</TooltipPopup>
              </Tooltip> : null}
              <button type="button" data-top-menu="" className={iconButton} onClick={event => void menu(event, section, index)}
                aria-label={t("orchestration.section.moreActionsFor", { title: section.title })}><EllipsisIcon className="size-3.5" /></button>
            </div>
            {!section.collapsed && (members.length
              ? <ul className="flex flex-col gap-px pl-2">
                  {(section.showAll ? members : short).map(shortcut)}
                  {hidden > 0 ? <li className="mx-0.5 list-none" data-thread-selection-safe="">
                    <button type="button" data-top-show-more="" aria-expanded={section.showAll} className={cn(pageButtonClass, "px-2.5")}
                      onClick={() => changeTopSections({ type: "showAll", id: section.id })}>
                      {section.showAll ? t("sidebar.projects.showLess") : t("sidebar.projects.showMore", { count: hidden })}
                    </button>
                  </li> : null}
                </ul>
              : <p className="px-7 py-1 text-xs text-sidebar-muted-foreground">{t("orchestration.section.empty")}</p>)}
          </li>
        );
      })}
      {editing !== undefined && <TopSectionDialog {...(editing ? { section: editing } : {})} close={() => setEditing(undefined)} />}
    </>
  );
}

interface SectionRowProps {
  id: string;
  thread: EnvironmentThreadShell;
  card: Goat2SidebarCard;
  keyOf: (thread: EnvironmentThreadShell) => string;
  actions: ShortcutActions | undefined;
  active: boolean;
  compact: boolean;
}

/** One thread in a top section: the project row's status language, inline rename and, when compact, one line. */
function SectionRow({ id, thread, card, keyOf, actions, active, compact }: SectionRowProps) {
  const t = useWebT();
  const key = keyOf(thread);
  const provider = resolveSidebarProviderEntry(actions?.providers, {
    providerInstanceId: thread.runtime?.providerInstanceId ?? thread.modelSelection.instanceId,
    providerName: thread.runtime?.providerName,
    model: thread.modelSelection.model,
  }).entry;
  const project = (actions?.projectName(thread, card) || cardProjectLabel(card) || t("sidebar.projects.noProject"))
    + (card.machine ? " · " + card.machine.name : "");
  const menuAt = (position: { x: number; y: number }) => actions?.menu(key, position, "section");
  const renaming = actions?.renaming?.key === key && actions.rename ? actions.rename : null;
  const more = (
    <button type="button" aria-label={t("orchestration.section.moreActionsFor", { title: thread.title })}
      className={iconButton + " opacity-0 group-hover/sidebar-row:opacity-100 focus-visible:opacity-100"}
      onClick={event => {
        const rect = event.currentTarget.getBoundingClientRect();
        menuAt({ x: rect.right, y: rect.bottom });
      }}><EllipsisIcon className="size-3.5" /></button>
  );
  if (renaming) {
    return (
      <li data-top-renaming={id} className="mx-0.5 flex min-w-0 list-none items-center rounded-md bg-sidebar-accent px-2.5 py-1">
        <renaming.Input title={actions?.renaming?.title ?? ""} onTitleChange={renaming.change}
          onCommit={() => renaming.commit(thread, actions?.renaming?.title ?? "")} onCancel={renaming.cancel} />
      </li>
    );
  }
  const button = (
    <button type="button" data-top-member={id} data-top-compact={compact ? "" : undefined} aria-current={active ? "page" : undefined}
      aria-description={compact ? project : undefined}
      onClick={() => actions?.open(id)}
      onContextMenu={(event: MouseEvent) => {
        event.preventDefault();
        menuAt({ x: event.clientX, y: event.clientY });
      }}
      className={"min-w-0 flex-1 cursor-pointer rounded-md px-2.5 py-1 text-left text-sidebar-foreground focus-visible:ring-2 focus-visible:ring-ring" + (active ? " bg-sidebar-row-active" : "")}>
      <span className="flex min-w-0 items-center gap-1.5 text-sm font-medium">
        {provider ? <ProviderInstanceIcon driverKind={provider.driverKind} displayName={provider.displayName}
          accentColor={provider.accentColor} acpRegistryAgentId={provider.acpRegistryAgentId}
          acpRegistryIconUrl={provider.acpRegistryIconUrl} iconClassName="size-3.5 shrink-0 opacity-60" tooltip={false} /> : null}
        <span dir="auto" className={"min-w-0 flex-1 truncate " + (card.status === "running" ? "font-normal text-sidebar-muted-foreground" : "font-semibold")}>{thread.title}</span>
        <TopSectionRowStatus thread={thread} card={card} threadKey={key} childAttention={actions?.childAttention?.(key)} />
      </span>
      {compact ? null : <span data-top-project="" className="block truncate text-xs text-sidebar-muted-foreground">{project}</span>}
    </button>
  );
  return (
    <li className="group/sidebar-row mx-0.5 flex min-w-0 list-none items-center rounded-md hover:bg-sidebar-accent">
      {compact ? <Tooltip>
        <TooltipTrigger render={button} />
        <TooltipPopup side="right">{project}</TooltipPopup>
      </Tooltip> : button}
      {more}
    </li>
  );
}
