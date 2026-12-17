// Manage live work for one member (Cycle 06): Open thread, Stop and Force stop, after the same confirmation the
// orchestration board asks (OrchestrationBoard.tsx stop). Stop is the ordinary stop_thread; Force stop is this host's
// force_stop with the run id seen when the menu opened. If the member's run changed since, nothing is sent and the
// person is asked to check again.
import { useId, useState, type KeyboardEvent } from "react";
import { confirmWithDialogFallback } from "../confirmDialog.ts";
import { toastManager } from "../components/ui/toast.tsx";
import { EllipsisIcon } from "../components/solar/index.tsx";
import { HintTooltip } from "../HintTooltip.tsx";
import { useWebT } from "../i18n/index.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { useMemberCard, type BoardHostClient } from "../features/board/index.ts";

export function LiveRescueMenu({ client, threadKey, title, onOpenThread }: {
  readonly client: BoardHostClient;
  readonly threadKey: string;
  readonly title: string;
  readonly onOpenThread: (key: string) => void;
}) {
  const t = useWebT();
  const menuId = useId();
  const card = useMemberCard(client, threadKey);
  const [open, setOpen] = useState<{ readonly runId: string | null } | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const running = Boolean(card?.activeRunId);
  const close = () => setOpen(null);
  const stop = async (force: boolean) => {
    const seenRun = open?.runId ?? null;
    close();
    const ok = await confirmWithDialogFallback(force ? t("board.forceStopConfirm", { title }) : t("board.stopConfirm", { title }), { variant: "destructive" });
    if (!ok) return;
    // Re-verify: the run the person decided about is still the one running.
    const now = client.getSnapshot().state.cards[threadKey]?.activeRunId ?? null;
    if (now === null || now !== seenRun) { setError(t("board.runChanged")); return; }
    setBusy(true);
    setError(null);
    if (force) {
      const answer = await client.changeOrchestration({ op: "force_stop", input: { threadId: threadKey, reason: t("board.forceStop"), runId: now } });
      setBusy(false);
      if (!answer.ok) setError(answer.error?.message || t("board.stopFailed"));
      // The engine has not taken the stop yet: it runs when it does (OrchestrationBoard.tsx stopPending).
      else if (answer.value?.forceStop?.status === "pending") toastManager.add({ type: "info", title: t("board.forceStop") + ": " + title });
      return;
    }
    const answer = await client.command({ type: "stop_thread", threadId: threadKey });
    setBusy(false);
    if (!answer.ok) setError(answer.error?.message || t("board.stopFailed"));
  };
  const onKeyDown = (event: KeyboardEvent<HTMLElement>) => {
    if (isImeComposingEvent(event)) return;
    if (event.key === "Escape" && open) {
      event.preventDefault();
      event.stopPropagation();
      close();
    }
  };
  return (
    <span className="board-rescue" onKeyDown={onKeyDown}>
      <HintTooltip label={t("board.rescue")}>
        <button type="button" className="board-icon-button" aria-label={t("board.rescue") + ": " + title} aria-haspopup="menu" aria-expanded={open !== null}
          aria-controls={open ? menuId : undefined} data-board-rescue={threadKey} disabled={busy}
          onClick={() => setOpen(open ? null : { runId: card?.activeRunId ?? null })}>
          <EllipsisIcon size={16} aria-hidden="true" />
        </button>
      </HintTooltip>
      {open ? (
        <span id={menuId} role="menu" className="board-menu" data-board-rescue-menu="">
          <button type="button" role="menuitem" className="board-menu__item" onClick={() => { close(); onOpenThread(threadKey); }}>{t("board.openThread")}</button>
          {running ? <button type="button" role="menuitem" className="board-menu__item" data-board-stop="" onClick={() => void stop(false)}>{t("board.stop")}</button> : null}
          {running && !card?.machine ? <button type="button" role="menuitem" className="board-menu__item board-menu__item--danger" data-board-force-stop="" onClick={() => void stop(true)}>{t("board.forceStop")}</button> : null}
        </span>
      ) : null}
      {error !== null ? <span className="board-note board-note--error" role="alert" data-board-rescue-error="">{error}</span> : null}
    </span>
  );
}

