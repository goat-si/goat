// Quick steer (Cycle 06): one instruction to one member (to: [memberId], never a broadcast). The draft lives in the
// board store, so closing the popover or the board keeps it; a send keeps one request id across retries of the same
// text and never resends by itself. Hold, offline, a read-only board and a member who left lock Send and keep the draft.
import { useId, useSyncExternalStore, type KeyboardEvent } from "react";
import type { BoardMembership, MachineRef } from "@goat2/contracts-rs";
import { useTextSecretCheck } from "../composer/useTextSecretCheck.tsx";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { keyOfMember, unknownMachine } from "../composer/composerSecretScope.ts";
import { useWebT } from "../i18n/index.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { useImeSafeFormProps } from "../ui-state/imeForm.ts";
import { type BoardStore, useBoardSelector } from "../features/board/index.ts";

const noSubscribe = () => () => {};
const LOCK_KEYS = { held: "board.heldNote", offline: "board.offline", readOnly: "board.readOnly", inactive: "board.inactive" } as const;

export function QuickSteerPopover({ store, machine, member, name, onClose }: {
  readonly store: BoardStore;
  /** The machine of the board. Its members can run on others. */
  readonly machine: MachineRef | null | undefined;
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
  const client = useOptionalHostClient();
  // The agent reads the Vault of the machine that it runs on, so a key is saved there or nowhere.
  const memberKey = useSyncExternalStore(client ? client.subscribe : noSubscribe, () => (client ? keyOfMember(client.getSnapshot().state.cards, member.threadKey, machine) : null), () => null);
  const { bar, box, write, send } = useTextSecretCheck({
    text: draft.text,
    setText: (text) => store.setDraft(member.memberId, text),
    send: () => void store.sendSteer(member),
    canSend: () => canSend,
    destination: memberKey ?? unknownMachine(member.hostName || name),
  });
  const submit = (event: { preventDefault: () => void }) => {
    event.preventDefault();
    send();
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
      {bar}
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
          ref={box}
          autoFocus
          value={draft.text}
          placeholder={t("board.placeholder")}
          aria-label={t("board.steerTo", { name })}
          onChange={(event) => write(event.target.value)}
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

