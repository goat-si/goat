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

  const [text, setText] = useState(draft.draftText);
  const [challenge, setChallenge] = useState<ProactiveDraftApprovalChallenge | null>(null);
  const [preparing, setPreparing] = useState(true);
  const [busy, setBusy] = useState<"send" | "discard" | null>(null);
  const [error, setError] = useState<string | null>(null);

  // oxlint-disable-next-line goat/react-effect-budget -- Mint a server-side approvalNonce challenge when opening the draft confirmation modal.
  useEffect(() => {
    let active = true;
    setPreparing(true);
    setError(null);
    setChallenge(null);
    void runProactiveAction(client, {
      action: "prepare_draft_send",
      draftId: draft.id,
    }).then(
      (res) => {
        if (!active) return;
        setPreparing(false);
        if (!res.ok || !res.result?.draftChallenge) {
          setError(res.errorMessage ?? webT("botHome.proactive.draftPrepareFailed"));
          return;
        }
        setChallenge(res.result.draftChallenge);
      },
      (err: unknown) => {
        if (!active) return;
        setPreparing(false);
        setError(err instanceof Error ? err.message : webT("botHome.proactive.draftPrepareFailed"));
      },
    );
    return () => {
      active = false;
    };
  }, [client, draft.id]);

  // oxlint-disable-next-line goat/react-effect-budget -- Bind Escape key to close the draft confirmation modal while idle.
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape" && busy === null) {
        event.preventDefault();
        onClose();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [busy, onClose]);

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
        return;
      }
      const nextDraft = res.result?.draft ?? null;
      if (nextDraft?.status === "ambiguous") {
        setError(tr("botHome.proactive.draftAmbiguous", { platform: platformLabel }));
        onResolved?.(nextDraft, res.result?.status);
        return;
      }
      if (nextDraft?.status === "failed") {
        setError(nextDraft.errorMessage ?? tr("botHome.proactive.draftSendFailed"));
        onResolved?.(nextDraft, res.result?.status);
        return;
      }
      onResolved?.(nextDraft, res.result?.status);
      onClose();
    } catch (err: unknown) {
      setBusy(null);
      setError(err instanceof Error ? err.message : tr("botHome.proactive.draftSendFailed"));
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
      onResolved?.({ ...draft, status: "discarded" }, res.result?.status);
      onClose();
    } catch (err: unknown) {
      setBusy(null);
      setError(err instanceof Error ? err.message : tr("botHome.proactive.draftDiscardFailed"));
    }
  };

  const canSend = !preparing && challenge !== null && text.trim().length > 0 && busy === null;

  const modal = (
    <div
      data-proactive-draft-backdrop=""
      onClick={() => {
        if (busy === null) onClose();
      }}
      style={{
        alignItems: "center",
        backgroundColor: "var(--goat2-scrim)",
        display: "flex",
        inset: 0,
        justifyContent: "center",
        padding: 16,
        position: "fixed",
        zIndex: 80,
      }}
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        aria-describedby={noteId}
        data-proactive-draft-modal={draft.id}
        onClick={(e) => e.stopPropagation()}
        style={{
          backgroundColor: "var(--surface-popover)",
          border: "1px solid var(--border-bevel-inner)",
          borderRadius: 14,
          boxShadow: "var(--composer-float)",
          boxSizing: "border-box",
          color: "var(--fg-primary)",
          display: "flex",
          flexDirection: "column",
          fontFamily: "var(--font-sans)",
          gap: 14,
          maxWidth: 520,
          padding: 20,
          width: "100%",
        }}
      >
        <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
          <h2
            id={titleId}
            style={{
              color: "var(--fg-primary)",
              fontSize: 15,
              fontWeight: 600,
              lineHeight: "20px",
              margin: 0,
            }}
          >
            {tr("botHome.proactive.draftModalTitle")}
          </h2>
          <div
            data-proactive-draft-target=""
            style={{
              color: "var(--fg-muted)",
              fontSize: 12,
              lineHeight: "17px",
            }}
          >
            {targetSummary}
          </div>
        </div>

        <div
          style={{
            backgroundColor: "var(--surface-code-well)",
            border: "1px solid var(--border-subtle)",
            borderRadius: 10,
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
            value={text}
            disabled={busy !== null}
            onChange={(e) => setText(e.currentTarget.value)}
            rows={4}
            style={{
              backgroundColor: "var(--surface-well)",
              border: "1px solid var(--border-bevel-inner)",
              borderRadius: 8,
              boxSizing: "border-box",
              color: "var(--fg-primary)",
              fontFamily: "var(--font-sans)",
              fontSize: 13,
              lineHeight: "18px",
              minHeight: 96,
              padding: "8px 10px",
              resize: "vertical",
              width: "100%",
            }}
          />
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
              color: "var(--signal-danger-text)",
              fontSize: 12,
              lineHeight: "17px",
            }}
          >
            {error}
          </div>
        ) : null}

        <div
          style={{
            alignItems: "center",
            display: "flex",
            flexWrap: "wrap",
            gap: 8,
            justifyContent: "flex-end",
          }}
        >
          <button
            type="button"
            className="bh-button"
            data-variant="outline"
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
            className="bh-button"
            data-variant="quiet"
            data-proactive-draft-cancel=""
            disabled={busy !== null}
            onClick={onClose}
          >
            {tr("settings.bot.cancel")}
          </button>
          <button
            type="button"
            data-proactive-draft-send=""
            disabled={!canSend}
            onClick={() => void handleSend()}
            style={{
              alignItems: "center",
              appearance: "none",
              backgroundColor: "var(--fg-primary)",
              border: "1px solid var(--fg-primary)",
              borderRadius: 8,
              color: "var(--fg-on-primary)",
              cursor: canSend ? "pointer" : "default",
              display: "inline-flex",
              fontFamily: "var(--font-sans)",
              fontSize: 12,
              fontWeight: 500,
              justifyContent: "center",
              lineHeight: "16px",
              minHeight: 28,
              opacity: canSend ? 1 : 0.5,
              padding: "4px 12px",
            }}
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
