// Settings > Bots > External HTTP API. The plaintext key returned by enable/rotate lives only in
// this mounted component's state; dismissing the reveal or leaving the bot drops that reference.
import { useId, useState, useSyncExternalStore, type KeyboardEvent, type ReactNode } from "react";
import { createPortal } from "react-dom";
import type { BotApiAttemptView, BotApiOp, BotApiResult } from "@goat2/contracts-rs";
import { useClient, useHostSelector } from "../../host/HostProvider.tsx";
import { hostHttpBase } from "../../host/hostHttpBase.ts";
import { useWebLocale, useWebT, type WebLocale } from "../../i18n/index.ts";
import { useEscapeLayer } from "../../cua/useEscapeLayer.ts";
import { Button, Chevron, FAINT, INK, MUTED, Toggle, text } from "../../providers/ui.tsx";
import {
  BotApiHostError,
  botApiErrorMessage,
  botApiHostPort,
  botApiStatusStore,
  type BotApiHostPort,
} from "../botApiHostAdapter.ts";
import { BORDER, BotCard, InlineError, Note, SUBTLE } from "./ui.tsx";
import { getClientSettings } from "../../hooks/useSettings";
import { formatFullTimestamp } from "../../timestampFormat.ts";

type WriteOp = "enable" | "rotate_key" | "disable" | "set_acts_as_owner";
type WriteRequest = Extract<BotApiOp, { readonly op: WriteOp }>;

export interface BotApiCardProps {
  readonly botId: string;
  readonly editable: boolean;
  /** Focused tests may supply a host double; the settings page uses the WebSocket adapter. */
  readonly host?: BotApiHostPort | undefined;
}

const factStyle = {
  ...text(12, MUTED),
  flexShrink: 0,
} as const;

function shellQuote(value: string): string {
  return `'${value.replaceAll("'", `'"'"'`)}'`;
}

const CURL_LINE_CONTINUATION = " \u005C";

// The owner dialog's focus: Cancel when it opens (the dialog itself while its buttons are
// disabled), back to what had it (the toggle) when it closes, and Tab kept inside. Module level, so
// the ref callback keeps one identity across renders.
function holdDialogFocus(node: HTMLDivElement | null) {
  if (!node) return;
  const previous = document.activeElement instanceof HTMLElement ? document.activeElement : null;
  (node.querySelector<HTMLButtonElement>("button:not([disabled])") ?? node).focus();
  return () => previous?.focus();
}

function keepDialogTab(event: KeyboardEvent<HTMLDivElement>) {
  if (event.key !== "Tab") return;
  const buttons = [...event.currentTarget.querySelectorAll<HTMLButtonElement>("button:not([disabled])")];
  const first = buttons.at(0);
  const last = buttons.at(-1);
  if (!first || !last) {
    event.preventDefault();
    event.currentTarget.focus();
  } else if (event.shiftKey && document.activeElement === first) {
    event.preventDefault();
    last.focus();
  } else if (!event.shiftKey && document.activeElement === last) {
    event.preventDefault();
    first.focus();
  }
}

function formatTime(value: string, locale: WebLocale): string {
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? value : formatFullTimestamp(value, getClientSettings().timestampFormat, locale);
}

function OwnerAccessDialog({ allowed, busy, error, onCancel, onConfirm }: {
  readonly allowed: boolean;
  readonly busy: boolean;
  readonly error: string | null;
  readonly onCancel: () => void;
  readonly onConfirm: () => void;
}): ReactNode {
  const tr = useWebT();
  const titleId = useId();
  const descriptionId = useId();

  useEscapeLayer({
    tier: "modalDialog",
    enabled: true,
    claims: () => true,
    onEscape: () => { if (!busy) onCancel(); },
  });

  const dialog = (
    <div
      data-bot-api-owner-backdrop=""
      onClick={() => { if (!busy) onCancel(); }}
      style={{
        alignItems: "center",
        backgroundColor: "var(--goat2-backdrop-scrim)",
        display: "flex",
        inset: 0,
        justifyContent: "center",
        padding: 16,
        position: "fixed",
        zIndex: 80,
      }}
    >
      <div
        ref={holdDialogFocus}
        tabIndex={-1}
        role="alertdialog"
        aria-modal="true"
        aria-labelledby={titleId}
        aria-describedby={descriptionId}
        data-bot-api-owner-dialog=""
        onClick={(event) => event.stopPropagation()}
        onKeyDown={keepDialogTab}
        style={{
          backgroundColor: "var(--surface-popover)",
          border: "var(--hairline-width) solid var(--border-bevel-inner)",
          borderRadius: "var(--radius-menu)",
          boxShadow: "var(--composer-float)",
          display: "flex",
          flexDirection: "column",
          gap: 14,
          maxWidth: 440,
          padding: 20,
          width: "100%",
        }}
      >
        <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
          <h2 id={titleId} style={{ margin: 0, ...text(15, INK, 600) }}>
            {tr("settings.bot.api.ownerDialogTitle")}
          </h2>
          <p id={descriptionId} style={{ margin: 0, ...text(13, MUTED) }}>
            {tr("settings.bot.api.ownerDialogBody")}
          </p>
        </div>
        <Note>{tr("settings.bot.api.ownerDialogApprovals")}</Note>
        {error ? <InlineError>{error}</InlineError> : null}
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button onClick={onCancel} disabled={busy}>{tr("settings.bot.cancel")}</Button>
          <Button primary onClick={onConfirm} disabled={!allowed || busy}>
            {busy ? tr("settings.bot.api.saving") : tr("settings.bot.api.ownerConfirm")}
          </Button>
        </div>
      </div>
    </div>
  );
  return typeof document === "undefined" ? dialog : createPortal(dialog, document.body);
}

export function BotApiCard({ botId, editable, host: override }: BotApiCardProps): ReactNode {
  const tr = useWebT();
  const locale = useWebLocale();
  const client = useClient();
  const online = useHostSelector((state) => state.connection === "open", Object.is);
  const port = override ?? botApiHostPort(client);
  const store = botApiStatusStore(port, botId);
  const subscription = store.subscription(online);
  const statusState = useSyncExternalStore(subscription.subscribe, store.getSnapshot, store.getSnapshot);
  const status = statusState.status;
  const loading = statusState.loading;
  const auditId = useId();
  const [busy, setBusy] = useState<WriteOp | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [writeRefused, setWriteRefused] = useState(false);
  const [issuedKey, setIssuedKey] = useState<string | null>(null);
  const [copied, setCopied] = useState<"key" | "curl" | null>(null);
  const [confirm, setConfirm] = useState<"rotate" | "disable" | null>(null);
  const [ownerWarning, setOwnerWarning] = useState(false);
  const [auditOpen, setAuditOpen] = useState(false);
  const [attempts, setAttempts] = useState<readonly BotApiAttemptView[] | null>(null);
  const [attemptsLoading, setAttemptsLoading] = useState(false);
  const [attemptsError, setAttemptsError] = useState<string | null>(null);

  const loadAttempts = () => {
    if (attemptsLoading) return;
    setAttemptsLoading(true);
    setAttemptsError(null);
    void port.run({ op: "list_attempts", botId }).then((result) => {
      if (result.kind !== "attempts" || result.botId !== botId) {
        setAttemptsError(tr("settings.bot.api.unexpectedReply"));
      } else {
        setAttempts(result.attempts);
      }
    }, (reason: unknown) => {
      setAttemptsError(botApiErrorMessage(reason));
    }).then(() => {
      setAttemptsLoading(false);
    });
  };

  const acceptResult = (result: BotApiResult) => {
    if (result.kind === "key_issued") {
      store.setStatus(result.status);
      setIssuedKey(result.key);
      setCopied(null);
    } else if (result.kind === "status") {
      store.setStatus(result.status);
      if (!result.status.enabled) setIssuedKey(null);
    } else {
      setError(tr("settings.bot.api.unexpectedReply"));
      return;
    }
    setAttempts(null);
    setConfirm(null);
    setOwnerWarning(false);
    if (auditOpen) void loadAttempts();
  };

  const runWrite = (request: WriteRequest) => {
    if (busy || !editable || !online || writeRefused) return;
    setBusy(request.op);
    setError(null);
    void port.run(request).then((result) => {
      acceptResult(result);
    }, (reason: unknown) => {
      if (reason instanceof BotApiHostError && reason.reason === "local_ui_only") {
        setWriteRefused(true);
        setOwnerWarning(false);
        setConfirm(null);
      }
      setError(botApiErrorMessage(reason));
    }).then(() => {
      setBusy(null);
    });
  };

  const copy = (field: "key" | "curl", value: string) => {
    setError(null);
    if (!navigator.clipboard?.writeText) {
      setError(tr("settings.bot.api.copyFailed"));
      return;
    }
    void navigator.clipboard.writeText(value).then(() => {
      setCopied(field);
    }, () => {
      setError(tr("settings.bot.api.copyFailed"));
    });
  };

  const canWrite = editable && online && !writeRefused;
  const origin = hostHttpBase() ?? (typeof window !== "undefined" ? window.location.origin : "");
  const curl = issuedKey && status
    ? [
        `curl -X POST ${shellQuote(`${origin}${status.path}`)}${CURL_LINE_CONTINUATION}`,
        `  -H ${shellQuote(`Authorization: Bearer ${issuedKey}`)}${CURL_LINE_CONTINUATION}`,
        `  -H 'Content-Type: application/json'${CURL_LINE_CONTINUATION}`,
        "  -d '{\"message\":\"Hello\"}'",
      ].join("\n")
    : null;
  const codeLabel = (code: string) => {
    if (code === "ok") return tr("settings.bot.api.code.ok");
    if (code === "working") return tr("settings.bot.api.code.working");
    if (code === "needs_approval") return tr("settings.bot.api.code.needsApproval");
    if (code === "unauthorized") return tr("settings.bot.api.code.unauthorized");
    if (code === "rate_limited") return tr("settings.bot.api.code.rateLimited");
    if (code === "no_longer_owner") return tr("settings.bot.api.code.noLongerOwner");
    if (code === "key_revoked") return tr("settings.bot.api.code.keyRevoked");
    return code;
  };
  const shownError = error ?? statusState.error;

  return (
    <BotCard
      title={tr("settings.bot.api.title")}
      description={tr("settings.bot.api.description")}
      data="api"
      busy={loading || busy !== null}
    >
      {loading ? <Note>{tr("settings.bot.api.loading")}</Note> : null}
      {!online && !loading ? <Note>{tr("settings.bot.api.connect")}</Note> : null}
      {status?.enabled === false ? (
        <div data-bot-api-off="" style={{ display: "flex", flexWrap: "wrap", alignItems: "center", gap: 8 }}>
          <span style={{ ...text(13, INK, 500), marginRight: "auto" }}>
            {tr("settings.bot.api.offSummary")}
          </span>
          <span style={factStyle}>{tr("settings.bot.api.ownerOff")}</span>
          {!canWrite ? <span data-bot-api-readonly="" style={factStyle}>{tr("settings.bot.api.readOnly")}</span> : null}
          <Button primary disabled={!canWrite || busy !== null} onClick={() => void runWrite({ op: "enable", botId })}>
            {busy === "enable" ? tr("settings.bot.api.enabling") : tr("settings.bot.api.enable")}
          </Button>
        </div>
      ) : null}
      {status?.enabled ? (
        <>
          <div data-bot-api-enabled="" style={{ display: "flex", flexDirection: "column", gap: 8 }}>
            <div style={{ display: "flex", flexWrap: "wrap", alignItems: "center", gap: 8 }}>
              <span style={{ ...text(13, INK, 600), marginRight: "auto" }}>{tr("settings.bot.api.enabled")}</span>
              {status.keyHint ? <code style={text(12, MUTED)}>{status.keyHint}</code> : null}
              <span style={text(12, MUTED)}>{tr("settings.bot.api.generation", { count: status.keyGeneration })}</span>
            </div>
            {status.issuedAt ? (
              <time dateTime={status.issuedAt} style={text(12, FAINT)}>
                {tr("settings.bot.api.issued", { time: formatTime(status.issuedAt, locale) })}
              </time>
            ) : null}
          </div>

          <div style={{ borderTop: "var(--hairline-width) solid " + BORDER, display: "flex", flexDirection: "column", gap: 8, paddingTop: 12 }}>
            <div style={{ display: "flex", flexWrap: "wrap", alignItems: "center", gap: 8 }}>
              <div style={{ display: "flex", flex: "1 1 240px", flexDirection: "column", gap: 2, minWidth: 0 }}>
                <span style={text(13, INK, 500)}>{tr("settings.bot.api.ownerTitle")}</span>
                <span style={text(12, MUTED)}>
                  {tr(status.actsAsOwner ? "settings.bot.api.ownerOnDescription" : "settings.bot.api.ownerOffDescription")}
                </span>
              </div>
              <span style={factStyle}>{tr(status.actsAsOwner ? "settings.bot.api.ownerOn" : "settings.bot.api.ownerOff")}</span>
              {!canWrite ? <span data-bot-api-readonly="" style={factStyle}>{tr("settings.bot.api.readOnly")}</span> : null}
              <Toggle
                on={status.actsAsOwner}
                label={tr("settings.bot.api.ownerTitle")}
                disabled={!canWrite || busy !== null}
                onChange={(next) => {
                  if (next) setOwnerWarning(true);
                  else void runWrite({ op: "set_acts_as_owner", botId, actsAsOwner: false });
                }}
              />
            </div>
            {!canWrite ? <Note>{tr("settings.bot.api.readOnlyNote")}</Note> : null}
          </div>

          {confirm === null ? (
            <div style={{ display: "flex", flexWrap: "wrap", gap: 8 }}>
              <Button disabled={!canWrite || busy !== null} onClick={() => { setConfirm("rotate"); setError(null); }}>
                {tr("settings.bot.api.rotate")}
              </Button>
              <Button danger disabled={!canWrite || busy !== null} onClick={() => { setConfirm("disable"); setError(null); }}>
                {tr("settings.bot.api.turnOff")}
              </Button>
            </div>
          ) : (
            <div data-bot-api-confirm={confirm} style={{ backgroundColor: SUBTLE, borderRadius: "max(1px, calc(var(--radius-control) - 2px))", display: "flex", flexDirection: "column", gap: 10, padding: 12 }}>
              <div style={text(13)}>
                {tr(confirm === "rotate" ? "settings.bot.api.rotateConfirm" : "settings.bot.api.disableConfirm")}
              </div>
              <div style={{ display: "flex", flexWrap: "wrap", gap: 8, justifyContent: "flex-end" }}>
                <Button disabled={busy !== null} onClick={() => setConfirm(null)}>{tr("settings.bot.cancel")}</Button>
                <Button
                  primary={confirm === "rotate"}
                  danger={confirm === "disable"}
                  disabled={!canWrite || busy !== null}
                  onClick={() => void runWrite({ op: confirm === "rotate" ? "rotate_key" : "disable", botId })}
                >
                  {confirm === "rotate" ? tr("settings.bot.api.rotate") : tr("settings.bot.api.turnOff")}
                </Button>
              </div>
            </div>
          )}

          <div style={{ borderTop: "var(--hairline-width) solid " + BORDER, paddingTop: 10 }}>
            <button
              type="button"
              aria-expanded={auditOpen}
              aria-controls={auditId}
              onClick={() => {
                const next = !auditOpen;
                setAuditOpen(next);
                if (next && attempts === null) void loadAttempts();
              }}
              style={{ all: "unset", alignItems: "center", boxSizing: "border-box", cursor: "pointer", display: "flex", gap: 8, width: "100%", ...text(13, MUTED, 500) }}
            >
              <Chevron open={auditOpen} />{tr("settings.bot.api.details")}
            </button>
            {auditOpen ? (
              <div id={auditId} data-bot-api-audit="" style={{ display: "flex", flexDirection: "column", gap: 10, paddingTop: 10 }}>
                <div style={{ display: "flex", justifyContent: "flex-end" }}>
                  <Button disabled={attemptsLoading} onClick={() => void loadAttempts()}>
                    {attemptsLoading ? tr("settings.bot.api.auditLoading") : tr("settings.bot.api.refresh")}
                  </Button>
                </div>
                {attemptsLoading && attempts === null ? <Note>{tr("settings.bot.api.auditLoading")}</Note> : null}
                {attemptsError ? <InlineError>{attemptsError}</InlineError> : null}
                {attempts?.length === 0 ? <Note>{tr("settings.bot.api.auditEmpty")}</Note> : null}
                {attempts && attempts.length > 0 ? (
                  <ol style={{ display: "flex", flexDirection: "column", gap: 10, listStyle: "none", margin: 0, padding: 0 }}>
                    {attempts.map((attempt, index) => (
                      <li key={`${attempt.at}:${attempt.code}:${index}`} data-bot-api-attempt="" style={{ backgroundColor: SUBTLE, borderRadius: "max(1px, calc(var(--radius-control) - 2px))", display: "flex", flexDirection: "column", gap: 5, padding: 10 }}>
                        <div style={{ display: "flex", flexWrap: "wrap", alignItems: "center", gap: 8 }}>
                          <time dateTime={attempt.at} style={{ ...text(12, MUTED), marginRight: "auto" }}>{formatTime(attempt.at, locale)}</time>
                          <span style={text(12, INK, 600)}>{attempt.status} · {codeLabel(attempt.code)}</span>
                          {attempt.asOwner ? <span data-bot-api-attempt-owner="" style={factStyle}>{tr("settings.bot.api.asOwner")}</span> : null}
                          {attempt.count > 1 ? <span style={factStyle}>{tr("settings.bot.api.merged", { count: attempt.count })}</span> : null}
                        </div>
                        {attempt.preview ? <div data-bot-api-attempt-preview="" style={{ ...text(12, MUTED), overflowWrap: "anywhere" }}>{attempt.preview}</div> : null}
                        {attempt.reason ? <div style={{ ...text(12, FAINT), overflowWrap: "anywhere" }}>{attempt.reason}</div> : null}
                      </li>
                    ))}
                  </ol>
                ) : null}
              </div>
            ) : null}
          </div>
        </>
      ) : null}

      {issuedKey && curl ? (
        <div data-bot-api-key-reveal="" style={{ backgroundColor: "var(--surface-code-well)", borderRadius: "var(--radius-control)", display: "flex", flexDirection: "column", gap: 12, padding: 12 }}>
          <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <strong style={text(13, INK, 600)}>{tr("settings.bot.api.keyTitle")}</strong>
            <span style={text(12, MUTED)}>{tr("settings.bot.api.keyOnce")}</span>
          </div>
          <div style={{ display: "flex", flexWrap: "wrap", alignItems: "center", gap: 8 }}>
            <code data-bot-api-key="" style={{ ...text(13, INK), flex: "1 1 240px", fontFamily: "var(--font-mono)", overflowWrap: "anywhere" }}>{issuedKey}</code>
            <Button onClick={() => void copy("key", issuedKey)}>
              {copied === "key" ? tr("settings.bot.api.copied") : tr("settings.bot.api.copyKey")}
            </Button>
          </div>
          <pre data-bot-api-curl="" style={{ backgroundColor: "var(--surface-code-well)", borderRadius: "max(1px, calc(var(--radius-control) - 2px))", margin: 0, overflow: "auto", padding: 10, ...text(12, INK), fontFamily: "var(--font-mono)" }}><code>{curl}</code></pre>
          <div style={{ display: "flex", flexWrap: "wrap", gap: 8, justifyContent: "flex-end" }}>
            <Button onClick={() => void copy("curl", curl)}>
              {copied === "curl" ? tr("settings.bot.api.copied") : tr("settings.bot.api.copyCurl")}
            </Button>
            <Button primary onClick={() => { setIssuedKey(null); setCopied(null); }}>{tr("settings.bot.api.done")}</Button>
          </div>
        </div>
      ) : null}
      {shownError && !ownerWarning ? <InlineError>{shownError}</InlineError> : null}
      {ownerWarning ? (
        <OwnerAccessDialog
          allowed={canWrite}
          busy={busy === "set_acts_as_owner"}
          error={error}
          onCancel={() => { if (!busy) { setOwnerWarning(false); setError(null); } }}
          onConfirm={() => {
            // Saving disables both buttons: the dialog keeps focus (and Tab) meanwhile.
            document.querySelector<HTMLElement>("[data-bot-api-owner-dialog]")?.focus();
            void runWrite({ op: "set_acts_as_owner", botId, actsAsOwner: true });
          }}
        />
      ) : null}
    </BotCard>
  );
}
