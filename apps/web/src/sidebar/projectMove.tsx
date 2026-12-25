// "Move to project" (#7315): files a thread under a project of its machine, or under none. A thread's menu opens it with
// its own chunk and its own React root on <body> (as the Theme Studio does), so the first screen carries none of it.
import { useState } from "react";
import { createRoot } from "react-dom/client";
import type { Project } from "@goat2/contracts-rs";
import "../i18n/groups/projectMove.ts";
import { Button } from "../components/ui/button";
import { Dialog, DialogDescription, DialogFooter, DialogHeader, DialogPopup, DialogTitle } from "../components/ui/dialog";
import { Input } from "../components/ui/input";
import { ScrollArea } from "../components/ui/scroll-area";
import type { HostClient } from "../host/client.ts";
import { localizeHostError } from "../i18n/hostErrors.ts";
import { useWebT } from "../i18n/index.ts";
import { CheckIcon } from "../lib/solar";
import { AppAtomRegistryProvider } from "../rpc/atomRegistry";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { FallbackToastProviders } from "../V1AppRootOverlay";
import { V1Boundary } from "../V1Boundary";
import type { Goat2SidebarCard } from "./cardShell.ts";

export type MoveCard = Pick<Goat2SidebarCard, "id" | "title" | "machine" | "projectId" | "status" | "workspace">;
type MoveClient = Pick<HostClient, "command" | "watchProjects">;
type WebT = ReturnType<typeof useWebT>;
interface Feed {
  readonly state?: "pending" | "live" | "unavailable" | (string & {});
  readonly projects: ReadonlyArray<Project>;
  readonly unavailable: string | null;
}

/** Why the host would refuse to move this thread now, in the person's words; null when it would not. */
export function projectMoveBlock(card: Pick<MoveCard, "status" | "workspace">, t: WebT): string | null {
  if (card.workspace && (card.workspace.mode !== "local" || card.workspace.worktreePath)) return t("projectMove.blockedWorktree");
  return ["running", "queued", "needs_you"].includes(card.status) ? t("projectMove.blockedRunning") : null;
}

/** The projects a thread can go to: live ones whose name or folder holds the search text, by name. */
export function movableProjects(projects: ReadonlyArray<Project>, query: string): ReadonlyArray<Project> {
  const term = query.trim().toLocaleLowerCase();
  return projects
    .filter((p) => p.deletedAt == null && p.archivedAt == null)
    .filter((p) => !term || p.title.toLocaleLowerCase().includes(term) || p.workspaceRoot.toLocaleLowerCase().includes(term))
    .sort((a, b) => a.title.localeCompare(b.title));
}

const ROW = "flex w-full shrink-0 items-center gap-2 rounded-md px-2 py-1.5 text-left hover:bg-sidebar-row-hover focus-visible:bg-sidebar-row-hover aria-disabled:opacity-60";

export function ProjectMoveDialog({ client, card, feed, onClose }: {
  readonly client: MoveClient;
  readonly card: MoveCard;
  readonly feed: Feed;
  readonly onClose: () => void;
}) {
  const t = useWebT();
  const [query, setQuery] = useState("");
  const [moving, setMoving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const blocked = projectMoveBlock(card, t);
  const projects = movableProjects(feed.projects, query);

  const move = async (projectId: string | null) => {
    if (moving) return;
    // Also for the project it is in: that takes along side chats an earlier move left behind.
    setMoving(true);
    setError(null);
    const failed = t("projectMove.failed");
    const refusal = await client.command({
      type: "set_thread_project", threadId: card.id, projectId, ...(card.machine ? { machine: card.machine } : {}),
    }).then(
      (answer) => (answer.ok ? null : answer.error?.message ? localizeHostError(answer.error.message) : failed),
      (reason: unknown) => (reason instanceof Error && reason.message ? localizeHostError(reason.message) : failed),
    );
    if (refusal === null) return onClose();
    setError(refusal);
    setMoving(false);
  };
  const row = (id: string | null, title: string, detail: string) => (
    <button type="button" key={id ?? "none"} className={ROW} aria-disabled={moving || undefined} aria-current={card.projectId === id || undefined}
      data-project-move-target={id ?? "none"} onClick={() => void move(id)}>
      <span className="flex min-w-0 flex-1 flex-col">
        <span className="truncate text-[13px] font-semibold">{title}</span>
        <span className="truncate text-xs text-muted-foreground">{detail}</span>
      </span>
      {card.projectId === id ? <CheckIcon aria-hidden="true" className="size-4 shrink-0" /> : null}
    </button>
  );

  return (
    <Dialog open onOpenChange={(open) => { if (!open) onClose(); }}>
      <DialogPopup data-project-move="" className="sm:max-w-md">
        <DialogHeader>
          <DialogTitle>{t("projectMove.title")}</DialogTitle>
          <DialogDescription className="truncate">{card.title}</DialogDescription>
        </DialogHeader>
        {blocked ? <p className="px-5 pb-4 text-sm text-muted-foreground" data-project-move-blocked="">{blocked}</p> : (
          <div className="flex min-h-0 flex-col gap-2 pb-4">
            <div className="px-5">
              <Input nativeInput autoFocus type="search" aria-label={t("projectMove.search")} placeholder={t("projectMove.search")}
                value={query} onChange={(event) => setQuery(event.target.value)}
                onKeyDown={(event) => {
                  if (event.key !== "Enter" || isImeComposingEvent(event) || !query.trim() || !projects[0]) return;
                  event.preventDefault();
                  void move(projects[0].id);
                }} />
            </div>
            {/* One height for every list, so a search or a late answer moves nothing. */}
            <div className="h-[min(22rem,46vh)] min-h-0">
              <ScrollArea scrollFade>
                <div className="flex flex-col px-3" aria-busy={moving || feed.state === "pending"}>
                  {query.trim() ? null : row(null, t("projectMove.none"), t("projectMove.noneDetail"))}
                  {projects.map((project) => row(project.id, project.title, project.workspaceRoot))}
                  {feed.unavailable ? <p className="p-2 text-sm text-muted-foreground">{localizeHostError(feed.unavailable)}</p>
                    : feed.state === "pending" ? <p className="p-2 text-sm text-muted-foreground">{t("projectMove.loading")}</p>
                    : projects.length === 0 && query.trim() ? <p className="p-2 text-sm text-muted-foreground">{t("projectMove.noMatch")}</p> : null}
                </div>
              </ScrollArea>
            </div>
            <p className="px-5 text-xs text-muted-foreground">{t("projectMove.note")}</p>
            {error ? <p role="alert" className="px-5 text-sm text-destructive-foreground">{error}</p> : null}
          </div>
        )}
        {blocked ? <DialogFooter><Button variant="outline" onClick={onClose}>{t("projectMove.close")}</Button></DialogFooter> : null}
      </DialogPopup>
    </Dialog>
  );
}

let closeOpen: (() => void) | null = null;

export function openProjectMove(client: MoveClient, card: MoveCard): void {
  closeOpen?.();
  const opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
  const element = document.createElement("div");
  document.body.append(element);
  const root = createRoot(element);
  let stop: (() => void) | null = null;
  let closed = false;
  const close = () => {
    if (closed) return;
    closed = true;
    closeOpen = null;
    stop?.();
    root.unmount();
    element.remove();
    if (opener?.isConnected) opener.focus();
  };
  const show = (feed: Feed) => {
    if (closed) return;
    root.render(
      <V1Boundary>
        <AppAtomRegistryProvider>
          <FallbackToastProviders>
            <ProjectMoveDialog client={client} card={card} feed={feed} onClose={close} />
          </FallbackToastProviders>
        </AppAtomRegistryProvider>
      </V1Boundary>,
    );
  };
  closeOpen = close;
  show({ state: "pending", projects: [], unavailable: null });
  stop = card.machine ? client.watchProjects(show, card.machine) : client.watchProjects(show);
}
