// Quick steer (Cycle 06): one instruction to one member (to: [memberId], never a broadcast). The draft lives in the
// board store, so closing the popover or the board keeps it; a send keeps one request id across retries of the same
// text and never resends by itself. Hold, offline, a read-only board and a member who left lock Send and keep the draft.
import { useId, type KeyboardEvent } from "react";
import type { BoardMembership } from "@goat2/contracts-rs";
import { useWebT } from "../i18n/index.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { useImeSafeFormProps } from "../ui-state/imeForm.ts";
import { type BoardStore, useBoardSelector } from "../features/board/index.ts";

const LOCK_KEYS = { held: "board.heldNote", offline: "board.offline", readOnly: "board.readOnly", inactive: "board.inactive" } as const;

export function QuickSteerPopover({ store, member, name, onClose }: {
  readonly store: BoardStore;
  readonly member: BoardMembership;
  readonly name: string;
  readonly onClose: () => void;
}) {
  const t = useWebT();
  const titleId = useId();
  const ime = useImeSafeFormProps();
  const draft = useBoardSelector(store, (snapshot) => snapshot.drafts.get(member.memberId)) ?? store.draftFor(member.memberId);
  const held = useBoardSelector(store, (snapshot) => snapshot.held);
  // Re-read on every board change that can lock sending (hold, connection, summary, members).
  const lock = useBoardSelector(store, () => store.sendLock(member));
  const canSend = lock === null && !draft.sending && draft.text.trim() !== "";
  const submit = (event: { preventDefault: () => void }) => {
    event.preventDefault();
    if (canSend) void store.sendSteer(member);
  };
  const onKeyDown = (event: KeyboardEvent<HTMLElement>) => {
    if (isImeComposingEvent(event)) return;
    if (event.key === "Escape") {
      // The popover closes first; the board stays open until the next Escape.
      event.preventDefault();
      event.stopPropagation();
      onClose();
    } else if (event.key === "Enter" && (event.metaKey || event.ctrlKey)) {
      submit(event);
    }
  };
  return (
    <div className="board-popover" role="dialog" aria-labelledby={titleId} data-board-steer={member.memberId} onKeyDown={onKeyDown}>
      <form className="board-steer" onSubmit={submit} {...ime}>
        <div className="board-steer__head">
          <span id={titleId} className="board-steer__title">{t("board.steerTo", { name })}</span>
          <button type="button" className="board-button board-button--quiet" data-board-hold="" aria-pressed={held} onClick={() => store.setHeld(!held)}>
            {held ? t("board.resume") : t("board.hold")}
          </button>
        </div>
        <textarea
          className="board-input board-steer__input"
          rows={3}
          autoFocus
          value={draft.text}
          placeholder={t("board.placeholder")}
          aria-label={t("board.steerTo", { name })}
          onChange={(event) => store.setDraft(member.memberId, event.target.value)}
        />
        {lock !== null ? <p className="board-note" role="status" data-board-lock={lock}>{t(LOCK_KEYS[lock])}</p> : null}
        {lock === null && draft.error !== null ? <p className="board-note board-note--error" role="alert" data-board-send-error={draft.error}>{t("board.sendFailed")}</p> : null}
        <div className="board-steer__actions">
          <button type="submit" className="board-button board-button--primary" data-board-send="" disabled={!canSend} aria-busy={draft.sending}>
            {draft.error !== null ? t("board.retry") : t("board.send")}
          </button>
        </div>
      </form>
    </div>
  );
}

