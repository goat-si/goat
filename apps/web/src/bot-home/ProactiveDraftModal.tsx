// Human-confirmed Draft Reply modal for passive Slack/Discord channel highlights.
// Obtains a single-use server-minted approvalNonce via `prepare_draft_send`, binds the edited
// reply text with `sha256HexUtf8(text)`, and never auto-sends.
import { useEffect, useId, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import type {
  ProactiveDraft,
  ProactiveDraftApprovalChallenge,
  ProactiveStatusSnapshot,
} from "@goat2/contracts-rs";
import { sha256HexUtf8 } from "@goat2/client";
import { useClient } from "../host/HostProvider.tsx";
import { useWebT, webT } from "../i18n/index.ts";
import { localizeHostError } from "../i18n/hostErrors.ts";
import { useLatestRef } from "../lib/useLatest.ts";
import { KeptTextChanged } from "../ui-state/KeptTextChanged.tsx";
import { keptPlace, useKeptEdit } from "../ui-state/keptText.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { XIcon } from "../components/solar/index.tsx";
import { runProactiveAction } from "./proactiveClient.ts";

export interface ProactiveDraftModalProps {
  readonly draft: ProactiveDraft;
  readonly onClose: () => void;
  readonly onResolved?: ((draft: ProactiveDraft | null, status?: ProactiveStatusSnapshot) => void) | undefined;
}

export function ProactiveDraftModal({
  draft,
  onClose,
  onResolved,
}: ProactiveDraftModalProps): ReactNode {
  const tr = useWebT();
  const client = useClient();
  const titleId = useId();
  const noteId = useId();
  const textareaId = useId();

  // The person's changes to the bot's reply. Closing keeps them; sending or discarding the draft ends them.
  const edit = useKeptEdit(keptPlace("proactive-draft", draft.id), draft.draftText);
  const text = edit.text;
  const [challenge, setChallenge] = useState<ProactiveDraftApprovalChallenge | null>(null);
  const [preparing, setPreparing] = useState(true);
  const [busy, setBusy] = useState<"send" | "discard" | null>(null);
  const [error, setError] = useState<string | null>(null);
  // A send spends its approval, so every failed one asks for a new nonce before Send is offered again.
  const [approvalRound, setApprovalRound] = useState(0);

  // oxlint-disable-next-line goat/react-effect-budget -- Mint a server-side approvalNonce challenge when opening the draft confirmation modal.
  useEffect(() => {
    let active = true;
    setPreparing(true);
    setChallenge(null);
    // The message of the failed send stays; a refusal of the new approval only fills an empty slot.
    const fail = (message: string) => setError((current) => current ?? message);
    void runProactiveAction(client, {
      action: "prepare_draft_send",
      draftId: draft.id,
    }).then(
      (res) => {
        if (!active) return;
        setPreparing(false);
        if (!res.ok || !res.result?.draftChallenge) {
          fail(res.errorMessage ?? webT("botHome.proactive.draftPrepareFailed"));
          return;
        }
        setChallenge(res.result.draftChallenge);
      },
      (err: unknown) => {
        if (!active) return;
        setPreparing(false);
        fail(err instanceof Error ? localizeHostError(err.message) : webT("botHome.proactive.draftPrepareFailed"));
      },
    );
    return () => {
      active = false;
    };
  }, [client, draft.id, approvalRound]);

  const busyRef = useLatestRef(busy);
  const onCloseRef = useLatestRef(onClose);

  // oxlint-disable-next-line goat/react-effect-budget -- Bind Escape key to close the draft confirmation modal while idle and restore prior focus on unmount.
  useEffect(() => {
    const previous = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const onKey = (event: KeyboardEvent) => {
      if (isImeComposingEvent(event)) return;
      if (event.key === "Escape" && busyRef.current === null) {
        event.preventDefault();
        onCloseRef.current();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("keydown", onKey);
      if (previous?.isConnected) previous.focus();
    };
  }, [busyRef, onCloseRef]);

  const platformLabel =
    draft.platform === "slack"
      ? tr("botHome.proactive.source.slack")
      : tr("botHome.proactive.source.discord");
  const channelLabel = draft.channelName || draft.channelId;
  const targetSummary = draft.threadTs
    ? tr("botHome.proactive.draftTargetThread", {
        platform: platformLabel,
        channel: channelLabel,
        thread: draft.threadTs,
      })
    : tr("botHome.proactive.draftTargetChannel", {
        platform: platformLabel,
        channel: channelLabel,
      });

  const handleSend = async () => {
    if (busy !== null || !challenge) return;
    const trimmed = text.trim();
    if (!trimmed) {
      setError(tr("botHome.proactive.draftEmptyError"));
      return;
    }
    setBusy("send");
    setError(null);
    const renewApproval = () => {
      setChallenge(null);
      setApprovalRound((round) => round + 1);
    };
    try {
      const digest = sha256HexUtf8(text);
      const res = await runProactiveAction(client, {
        action: "send_draft",
        draftId: draft.id,
        approvalNonce: challenge.approvalNonce,
        expectedChannelId: challenge.channelId,
        ...(challenge.threadTs !== undefined ? { expectedThreadTs: challenge.threadTs } : {}),
        text,
        approvedTextSha256: digest,
      });
      setBusy(null);
      if (!res.ok) {
        setError(res.errorMessage ?? tr("botHome.proactive.draftSendFailed"));
        renewApproval();
        return;
      }
      const nextDraft = res.result?.draft ?? null;
      if (nextDraft?.status === "ambiguous") {
        setError(tr("botHome.proactive.draftAmbiguous", { platform: platformLabel }));
        renewApproval();
        onResolved?.(nextDraft, res.result?.status);
        return;
      }
      if (nextDraft?.status === "failed") {
        setError(nextDraft.errorMessage ?? tr("botHome.proactive.draftSendFailed"));
        renewApproval();
        onResolved?.(nextDraft, res.result?.status);
        return;
      }
      edit.drop();
      onResolved?.(nextDraft, res.result?.status);
      onClose();
    } catch (err: unknown) {
      setBusy(null);
      setError(err instanceof Error ? localizeHostError(err.message) : tr("botHome.proactive.draftSendFailed"));
      renewApproval();
    }
  };

  const handleDiscard = async () => {
    if (busy !== null) return;
    setBusy("discard");
    setError(null);
    try {
      const res = await runProactiveAction(client, {
        action: "discard_draft",
        draftId: draft.id,
      });
      setBusy(null);
      if (!res.ok) {
        setError(res.errorMessage ?? tr("botHome.proactive.draftDiscardFailed"));
        return;
      }
      edit.drop();
      onResolved?.({ ...draft, status: "discarded" }, res.result?.status);
      onClose();
    } catch (err: unknown) {
      setBusy(null);
      setError(err instanceof Error ? localizeHostError(err.message) : tr("botHome.proactive.draftDiscardFailed"));
    }
  };

  const canSend = !preparing && challenge !== null && text.trim().length > 0 && busy === null;

  const modal = (
    <div
      data-proactive-draft-backdrop=""
      className="goat2-modal-backdrop"
      onClick={() => {
        if (busy === null) onClose();
      }}
      style={{ zIndex: 80 }}
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        aria-describedby={noteId}
        data-proactive-draft-modal={draft.id}
        className="goat2-modal-dialog"
        onClick={(e) => e.stopPropagation()}
        style={{ maxWidth: 520 }}
      >
        <div className="goat2-modal-header">
          <div style={{ minWidth: 0, flex: 1 }}>
            <h2 id={titleId} className="goat2-modal-title">
              {tr("botHome.proactive.draftModalTitle")}
            </h2>
            <div data-proactive-draft-target="" className="goat2-modal-description">
              {targetSummary}
            </div>
          </div>
          <button
            type="button"
            className="goat2-modal-close"
            disabled={busy !== null}
            onClick={onClose}
            aria-label={tr("settings.bot.cancel")}
          >
            <XIcon aria-hidden="true" style={{ width: 16, height: 16 }} />
          </button>
        </div>

        <div className="goat2-modal-body" style={{ display: "flex", flexDirection: "column", gap: 14 }}>
          <div
            style={{
              backgroundColor: "var(--surface-code-well)",
              border: "1px solid var(--border-subtle)",
              borderRadius: "var(--radius-control)",
              display: "flex",
              flexDirection: "column",
              gap: 4,
              padding: "10px 12px",
            }}
          >
            <div
              style={{
                color: "var(--fg-muted)",
                fontSize: 12,
                fontWeight: 500,
                lineHeight: "16px",
              }}
            >
              {tr("botHome.proactive.draftSourceFrom", { author: draft.authorLabel })}
            </div>
            <div
              data-proactive-draft-excerpt=""
              style={{
                color: "var(--fg-secondary)",
                fontSize: 13,
                lineHeight: "18px",
                whiteSpace: "pre-wrap",
              }}
            >
              {draft.sourceExcerpt}
            </div>
          </div>

          <div
            id={noteId}
            data-proactive-draft-safety=""
            style={{
              color: "var(--fg-muted)",
              fontSize: 12,
              lineHeight: "17px",
            }}
          >
            {tr("botHome.proactive.draftNeverAutoSent")}
          </div>

          <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
            <label
              htmlFor={textareaId}
              style={{
                color: "var(--fg-muted)",
                fontSize: 12,
                fontWeight: 500,
                lineHeight: "16px",
              }}
            >
              {tr("botHome.proactive.draftReplyLabel")}
            </label>
            <textarea
              id={textareaId}
              data-proactive-draft-textarea=""
              className="goat2-modal-textarea"
              value={text}
              disabled={busy !== null}
              onChange={(e) => edit.write(e.currentTarget.value)}
              rows={4}
              style={{ minHeight: 96, resize: "vertical" }}
            />
            {edit.newer ? <KeptTextChanged disabled={busy !== null} onUseNew={edit.drop} /> : null}
          </div>

          {preparing ? (
            <div role="status" style={{ color: "var(--fg-muted)", fontSize: 12, lineHeight: "16px" }}>
              {tr("botHome.proactive.draftPreparing")}
            </div>
          ) : null}

          {error ? (
            <div
              role="alert"
              data-proactive-draft-error=""
              style={{
                color: "var(--goat2-danger-text)",
                fontSize: 12,
                lineHeight: "17px",
              }}
            >
              {error}
            </div>
          ) : null}
        </div>

        <div className="goat2-modal-footer">
          <button
            type="button"
            className="goat2-modal-btn"
            data-proactive-draft-discard=""
            disabled={busy !== null}
            onClick={() => void handleDiscard()}
            style={{ marginRight: "auto" }}
          >
            {busy === "discard"
              ? tr("botHome.proactive.draftDiscarding")
              : tr("botHome.proactive.draftDiscard")}
          </button>
          <button
            type="button"
            className="goat2-modal-btn"
            data-variant="ghost"
            data-proactive-draft-cancel=""
            disabled={busy !== null}
            onClick={onClose}
          >
            {tr("settings.bot.cancel")}
          </button>
          <button
            type="button"
            className="goat2-modal-btn"
            data-variant="primary"
            data-proactive-draft-send=""
            disabled={!canSend}
            onClick={() => void handleSend()}
          >
            {busy === "send"
              ? tr("botHome.proactive.draftSending")
              : tr("botHome.proactive.draftSend")}
          </button>
        </div>
      </div>
    </div>
  );

  return typeof document === "undefined" ? modal : createPortal(modal, document.body);
}
