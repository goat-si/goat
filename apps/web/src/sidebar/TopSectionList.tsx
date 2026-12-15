import { useEffect, useRef, useState, type MouseEvent } from "react";
import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/models";
import type { ContextMenuItem } from "@goat2/contracts";
import { ProviderInstanceIcon } from "../components/chat/ProviderInstanceIcon.tsx";
import type { SidebarProviderEntry } from "../components/sidebar/SidebarThreadRow.tsx";
import { ChevronRightIcon, EllipsisIcon, EyeIcon, EyeOffIcon, PlusIcon } from "../components/solar/index.tsx";
import { Button } from "../components/ui/button.tsx";
import { Dialog, DialogAction, DialogFooter, DialogHeader, DialogPopup, DialogTitle } from "../components/ui/dialog.tsx";
import { Input } from "../components/ui/input.tsx";
import { confirmWithDialogFallback } from "../confirmDialog.ts";
import { showContextMenuFallback } from "../contextMenuFallback.ts";
import { useOptionalHostClient, useOptionalHostSelector } from "../host/HostProvider.tsx";
import { cardsSettled } from "../host/store.ts";
import { threadKey } from "../host/threadIdentity.ts";
import "../i18n/groups/orchestration.ts";
import { useWebT } from "../i18n/index.ts";
import { projectFolderOf, type Goat2SidebarCard } from "./cardShell.ts";
import { changeTopSections, type TopSection, type TopSections } from "./topSections.ts";

export interface TopSectionDialogProps {
  member?: string;
  section?: TopSection;
  close: () => void;
}

export function TopSectionDialog({ member, section, close }: TopSectionDialogProps) {
  const t = useWebT();
  const [title, setTitle] = useState(section?.title ?? "");
  const input = useRef<HTMLInputElement>(null);
  const label = section ? t("orchestration.section.rename") : t("orchestration.section.newWithThread");
  return (
    <Dialog open onOpenChange={open => { if (!open) close(); }}>
      <DialogPopup initialFocus={input} className="max-w-sm">
        <form onSubmit={event => {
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
            <DialogAction type="submit" disabled={!title.trim()}>{t("orchestration.top.save")}</DialogAction>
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
  menu: (key: string, position: { x: number; y: number }, fromSearch: boolean) => void;
}

interface Props {
  state: TopSections;
  threads: readonly EnvironmentThreadShell[];
  keyOf: (thread: EnvironmentThreadShell) => string;
  cardByKey: ReadonlyMap<string, Goat2SidebarCard>;
  actions: ShortcutActions | undefined;
  active: string | null;
}
const iconButton = "flex size-6 shrink-0 cursor-pointer items-center justify-center rounded-sm text-sidebar-muted-foreground hover:bg-sidebar-accent hover:text-sidebar-foreground focus-visible:ring-2 focus-visible:ring-ring";

export function TopSectionList({ state, threads, keyOf, cardByKey, actions, active }: Props) {
  const t = useWebT();
  const [editing, setEditing] = useState<TopSection | null | undefined>(undefined);
  const client = useOptionalHostClient();
  const subscription = useOptionalHostSelector(client, s =>
    s.connection === "open" && cardsSettled(s.state) ? s.state.cardsSubId : null, null);
  const partial = client?.projectPages?.partial;
  // ratchet-allow react-effect-hooks -- restore saved shortcuts outside the synchronized project windows after reconnect
  useEffect(() => {
    if (!client || !subscription || !partial || !state.sections.length) return;
    void client.lookupProjectCards(state.sections.flatMap(section => section.members));
  }, [client, subscription, partial, state.sections]);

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
    if (picked === "delete" && await confirmWithDialogFallback(t("orchestration.top.delete", { title: section.title }), { variant: "destructive" })) {
      changeTopSections({ type: "delete", id });
    }
  }
  function shortcut(id: string) {
    const row = rows.get(id);
    if (!row) return null;
    const { thread, card } = row;
    const provider = actions?.providers.get(thread.runtime?.providerInstanceId ?? thread.modelSelection.instanceId);
    const project = actions?.projectName(thread, card) || projectFolderOf(card) || t("sidebar.projects.noProject");
    const openMenu = (event: MouseEvent) => {
      event.preventDefault();
      actions?.menu(keyOf(thread), { x: event.clientX, y: event.clientY }, true);
    };
    return (
      <li key={id} className="group/shortcut mx-0.5 flex min-w-0 list-none items-center rounded-md hover:bg-sidebar-accent">
        <button type="button" data-top-member={id} aria-current={active === id ? "page" : undefined}
          onClick={() => actions?.open(id)} onContextMenu={openMenu}
          className="min-w-0 flex-1 cursor-pointer rounded-md px-2.5 py-1 text-left text-sidebar-foreground focus-visible:ring-2 focus-visible:ring-ring aria-current:bg-sidebar-row-active">
          <span className="flex min-w-0 items-center gap-1.5 text-sm font-medium">
            {provider ? <ProviderInstanceIcon driverKind={provider.driverKind} displayName={provider.displayName}
              accentColor={provider.accentColor} acpRegistryAgentId={provider.acpRegistryAgentId}
              acpRegistryIconUrl={provider.acpRegistryIconUrl} iconClassName="size-3.5 shrink-0 opacity-60" /> : null}
            <span dir="auto" className="truncate">{thread.title}</span>
            {card.needsYou || card.unread ? <span className="size-1.5 shrink-0 rounded-full bg-[var(--signal-needs)]" /> : null}
          </span>
          <span className="block truncate text-xs text-sidebar-muted-foreground">{project}{card.machine ? " · " + card.machine.name : ""}</span>
        </button>
        <button type="button" aria-label={t("orchestration.section.moreActionsFor", { title: thread.title })}
          className={iconButton + " opacity-0 group-hover/shortcut:opacity-100 focus-visible:opacity-100"}
          onClick={event => {
            const rect = event.currentTarget.getBoundingClientRect();
            actions?.menu(keyOf(thread), { x: rect.right, y: rect.bottom }, true);
          }}><EllipsisIcon className="size-3.5" /></button>
      </li>
    );
  }
  const visibility = t("orchestration.top.hide");
  return (
    <>
      <li className="mx-0.5 flex h-8 list-none items-center justify-between pr-1">
        <button type="button" data-top-new="" onClick={() => setEditing(null)}
          className="flex h-7 min-w-0 cursor-pointer items-center gap-1.5 rounded-md px-2 text-xs font-medium text-sidebar-muted-foreground hover:bg-sidebar-accent hover:text-sidebar-foreground">
          <PlusIcon className="size-3.5 shrink-0" /><span className="truncate">{t("orchestration.section.newWithThread")}</span>
        </button>
        {state.sections.length > 0 ? <button type="button" data-top-visibility="" aria-label={visibility} title={visibility}
          className={iconButton} aria-pressed={state.hideInProjects} onClick={() => changeTopSections({ type: "visibility" })}>
          {state.hideInProjects ? <EyeOffIcon className="size-3.5" /> : <EyeIcon className="size-3.5" />}
        </button> : null}
      </li>
      {state.sections.map((section, index) => {
        const members = section.members.filter(id => rows.has(id));
        return (
          <li key={section.id} data-top-section={section.id} className="min-w-0 list-none">
            <div className="mx-0.5 flex h-8 items-center rounded-md pr-1 hover:bg-sidebar-accent">
              <button type="button" data-top-toggle="" aria-expanded={!section.collapsed}
                className="flex h-7 min-w-0 flex-1 cursor-pointer items-center gap-1.5 rounded-md px-2 text-left text-sm font-medium text-sidebar-foreground"
                onClick={() => changeTopSections({ type: "collapse", id: section.id })}>
                <ChevronRightIcon className={"size-3 shrink-0 " + (section.collapsed ? "" : "rotate-90")} />
                <span className="flex-1 truncate">{section.title}</span>
                <span className="text-xs tabular-nums text-sidebar-muted-foreground">{members.length}</span>
              </button>
              <button type="button" data-top-menu="" className={iconButton} onClick={event => void menu(event, section, index)}
                aria-label={t("orchestration.section.moreActionsFor", { title: section.title })}><EllipsisIcon className="size-3.5" /></button>
            </div>
            {!section.collapsed && (members.length
              ? <ul className="flex flex-col gap-px pl-2">{members.map(shortcut)}</ul>
              : <p className="px-7 py-1 text-xs text-sidebar-muted-foreground">{t("orchestration.section.empty")}</p>)}
          </li>
        );
      })}
      {editing !== undefined && <TopSectionDialog {...(editing ? { section: editing } : {})} close={() => setEditing(undefined)} />}
    </>
  );
}
