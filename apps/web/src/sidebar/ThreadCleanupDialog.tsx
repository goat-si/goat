// The dialog of "Delete finished threads below" (threadCleanup.ts): what goes, whose folders hold work that exists nowhere else, and
// what stays and why. Then the progress, and every thread that was not deleted by name.
import "../i18n/groups/threadCleanup.ts";
import { useId, useSyncExternalStore, type ReactNode } from "react";
import type { ThreadCleanupFolder, ThreadCleanupItem } from "@goat2/contracts-rs";
import { Button } from "../components/ui/button";
import { Checkbox } from "../components/ui/checkbox";
import { Dialog, DialogAction, DialogDescription, DialogFooter, DialogHeader, DialogPopup, DialogTitle } from "../components/ui/dialog";
import { ScrollArea } from "../components/ui/scroll-area";
import { toastManager } from "../components/ui/toast";
import { threadKey } from "../host/threadIdentity.ts";
import { localizeHostError } from "../i18n/hostErrors.ts";
import { useWebT } from "../i18n/index.ts";
import { currentPalettePort } from "../palette/palettePort";
import { chosenThreads, heldThreads, type CleanupState, type ThreadCleanup } from "./threadCleanup.ts";
import { showThreadCleanup } from "./threadCleanupStore.ts";
import { notifyDeleteReceiptsChanged } from "./threadDeleteUndoToast.ts";

type T = ReturnType<typeof useWebT>;
const REASONS = {
  running: "threadCleanup.reason.running", needs_you: "threadCleanup.reason.needsYou", queued: "threadCleanup.reason.queued",
  background_work: "threadCleanup.reason.backgroundWork", never_finished: "threadCleanup.reason.neverFinished", pinned: "threadCleanup.reason.pinned",
  bot: "threadCleanup.reason.bot", moved_elsewhere: "threadCleanup.reason.movedElsewhere", has_kept_child: "threadCleanup.reason.hasKeptChild",
  changed: "threadCleanup.reason.changed", not_below: "threadCleanup.reason.notBelow", unsaved: "threadCleanup.reason.unsaved",
  not_recoverable: "threadCleanup.reason.notRecoverable",
} as const;

function reasonOf(t: T, item: ThreadCleanupItem): string {
  if (item.message) return localizeHostError(item.message);
  const known = REASONS[item.reason as keyof typeof REASONS];
  return known ? t(known) : t("threadCleanup.reason.notReached");
}

function Folder({ t, folder }: { readonly t: T; readonly folder: ThreadCleanupFolder }) {
  const counts = [
    folder.unreadable ? t("threadCleanup.unreadable") : null,
    folder.changedFiles > 0 ? t("threadCleanup.changedFiles", { count: folder.changedFiles }) : null,
    folder.unpushedCommits > 0 ? t("threadCleanup.unpushedCommits", { count: folder.unpushedCommits }) : null,
    folder.ignoredFiles > 0 ? t("threadCleanup.ignoredFiles", { count: folder.ignoredFiles }) : null,
  ];
  return (
    <span className="block text-xs">
      <span className="text-warning-foreground">{counts.filter(Boolean).join(" · ")}</span>
      <span className="block wrap-anywhere text-muted-foreground">{folder.path}</span>
    </span>
  );
}

function Row({ item, note, check }: { readonly item: ThreadCleanupItem; readonly note?: ReactNode; readonly check?: ReactNode }) {
  const Tag = check ? "label" : "div";
  return (
    <li className="[contain-intrinsic-size:auto_2rem] [content-visibility:auto]" data-thread-cleanup-row={item.threadId}>
      <Tag className="flex items-start gap-2.5 py-1.5 text-sm">
        {check}
        <span className="min-w-0 flex-1">
          <span className="line-clamp-2 wrap-anywhere">{item.title}</span>
          {note}
        </span>
      </Tag>
    </li>
  );
}

function Group({ title, hint, all, children }: { readonly title: string; readonly hint?: string; readonly all?: ReactNode; readonly children: ReactNode }) {
  const id = useId();
  return (
    <section aria-labelledby={id}>
      <div className="flex items-center gap-2.5 pb-1 text-xs font-medium text-muted-foreground">
        {all}
        <h3 id={id}>{title}</h3>
      </div>
      {hint ? <p className="pb-1 text-xs text-muted-foreground">{hint}</p> : null}
      <ul>{children}</ul>
    </section>
  );
}

const muted = (text: string) => <span className="block text-xs text-muted-foreground">{text}</span>;

/** Unsaved work first: it is what the person has to decide about. */
function Choice({ t, state, cleanup }: { readonly t: T; readonly state: CleanupState; readonly cleanup: ThreadCleanup }) {
  const held = heldThreads(state);
  const unsaved = state.items.filter((item) => item.state === "unsaved");
  const ready = state.items.filter((item) => item.state === "deletable");
  const kept = state.items.filter((item) => item.state !== "unsaved" && item.state !== "deletable");
  const box = (item: ThreadCleanupItem) => (
    <Checkbox
      className="mt-0.5"
      checked={state.picked.has(item.threadId) && !held.has(item.threadId)}
      disabled={held.has(item.threadId) || (item.state === "unsaved" && !state.recoverable)}
      onCheckedChange={(on) => cleanup.pick([item.threadId], on)}
    />
  );
  const free = ready.filter((item) => !held.has(item.threadId));
  const on = free.filter((item) => state.picked.has(item.threadId)).length;
  return (
    <>
      {unsaved.length > 0 ? (
        <Group title={t("threadCleanup.unsaved")} hint={t(state.recoverable ? "threadCleanup.unsavedHint" : "threadCleanup.unsavedPermanentHint")}>
          {unsaved.map((item) => (
            <Row key={item.threadId} item={item} check={box(item)} note={
              <>
                {item.folder ? <Folder t={t} folder={item.folder} /> : null}
                {held.has(item.threadId) ? muted(t("threadCleanup.reason.hasKeptChild")) : null}
              </>
            } />
          ))}
        </Group>
      ) : null}
      {ready.length > 0 ? (
        <Group title={t("threadCleanup.finished")} all={
          <Checkbox
            aria-label={t("threadCleanup.all")} checked={on > 0 && on === free.length} indeterminate={on > 0 && on < free.length} disabled={free.length === 0}
            onCheckedChange={(next) => cleanup.pick(free.map((item) => item.threadId), next)}
          />
        }>
          {ready.map((item) => (
            <Row key={item.threadId} item={item} check={box(item)} note={held.has(item.threadId) ? muted(t("threadCleanup.reason.hasKeptChild")) : null} />
          ))}
        </Group>
      ) : null}
      {kept.length > 0 ? (
        <Group title={t("threadCleanup.kept")}>
          {kept.map((item) => <Row key={item.threadId} item={item} note={muted(reasonOf(t, item))} />)}
        </Group>
      ) : null}
    </>
  );
}

function Outcome({ t, items }: { readonly t: T; readonly items: readonly ThreadCleanupItem[] }) {
  return (
    <Group title={t("threadCleanup.notDeleted")}>
      {items.map((item) => (
        <Row key={item.threadId} item={item} note={
          <>
            {muted(reasonOf(t, item))}
            {item.folder ? <Folder t={t} folder={item.folder} /> : null}
          </>
        } />
      ))}
    </Group>
  );
}

function leaveDeletedThread(cleanup: ThreadCleanup, deleted: readonly ThreadCleanupItem[]): void {
  const port = currentPalettePort();
  const active = port?.activeThreadId;
  if (active && deleted.some((item) => threadKey(item.threadId, cleanup.parent.machine) === active)) port.openNewThread();
}

export function ThreadCleanupDialog({ cleanup }: { readonly cleanup: ThreadCleanup }) {
  const t = useWebT();
  const state = useSyncExternalStore(cleanup.subscribe, cleanup.get, cleanup.get);
  const { phase } = state;
  const chosen = chosenThreads(state);
  const confirmed = state.items.filter((item) => state.confirmed.has(item.threadId));
  const deleted = confirmed.filter((item) => item.state === "deleted");
  const missed = confirmed.filter((item) => item.state !== "deleted");
  const close = () => showThreadCleanup(null);

  const run = async () => {
    await cleanup.start();
    const after = cleanup.get();
    const mine = after.items.filter((item) => after.confirmed.has(item.threadId));
    const gone = mine.filter((item) => item.state === "deleted");
    if (gone.length > 0) notifyDeleteReceiptsChanged();
    leaveDeletedThread(cleanup, gone);
    if (after.phase !== "done" || gone.length < mine.length) return;
    close();
    toastManager.add({
      type: "success", title: t("threadCleanup.deleted", { count: gone.length }),
      ...(after.recoverable ? { description: t("threadCleanup.recoverable") } : {}),
    });
  };

  const line = {
    checking: t("threadCleanup.checking", { count: state.items.length }),
    ready: state.items.length === 0 ? t("threadCleanup.none") : t("threadCleanup.summary", { count: chosen.length, total: state.items.length }),
    deleting: t("threadCleanup.deleting", { done: state.reached, count: confirmed.length }),
    done: t("threadCleanup.deleted", { count: deleted.length }),
    failed: t("threadCleanup.failed"),
  }[phase];

  return (
    <Dialog open onOpenChange={(open) => { if (!open && phase !== "deleting") close(); }}>
      <DialogPopup data-thread-cleanup={phase} className="sm:max-w-xl" showCloseButton={phase !== "deleting"}>
        <DialogHeader>
          <DialogTitle>{t("threadCleanup.title", { title: cleanup.parent.title })}</DialogTitle>
          <DialogDescription aria-live="polite">
            {line}
            {phase === "ready" && state.items.length > 0 ? " " + t(state.recoverable ? "threadCleanup.recoverable" : "threadCleanup.permanent") : null}
          </DialogDescription>
          {state.error !== null ? <p role="alert" className="text-sm text-destructive-foreground">{localizeHostError(state.error)}</p> : null}
        </DialogHeader>
        {/* One height in every state, so nothing moves under the pointer. */}
        <div className="h-[min(24rem,50vh)] min-h-0">
          <ScrollArea scrollFade>
            <div className="space-y-4 px-5 pb-4" aria-busy={phase === "checking" || phase === "deleting"}>
              {phase === "ready" ? <Choice t={t} state={state} cleanup={cleanup} /> : null}
              {phase === "done" && missed.length > 0 ? <Outcome t={t} items={missed} /> : null}
            </div>
          </ScrollArea>
        </div>
        <DialogFooter>
          {phase === "deleting" ? <Button variant="outline" onClick={cleanup.stop}>{t("threadCleanup.stop")}</Button> : (
            <DialogAction variant="outline" onClick={close}>{t(phase === "done" ? "threadCleanup.close" : "threadCleanup.cancel")}</DialogAction>
          )}
          {phase === "done" || phase === "failed" ? (
            <Button onClick={() => void cleanup.check()}>{t("threadCleanup.again")}</Button>
          ) : (
            <Button variant="destructive" disabled={phase !== "ready" || chosen.length === 0} onClick={() => void run()}>
              {t("threadCleanup.delete", { count: phase === "deleting" ? confirmed.length : chosen.length })}
            </Button>
          )}
        </DialogFooter>
      </DialogPopup>
    </Dialog>
  );
}
