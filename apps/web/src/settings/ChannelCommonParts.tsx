// Shared design-system UI primitives for unified Bot Channels (Slack, Discord, Telegram).
// Follows DESIGN.md (Recessed Precision / Layered Neutral): monochrome ink primaries, semantic tokens only,
// zero side-accent bars, zero nested cards, >= 12px typography floor, 400/500/600 weights only.
import { useEffect, useId, useRef, useState, type CSSProperties, type KeyboardEvent, type ReactNode } from "react";
import type { ChannelConnectionConfig, ChannelPlatform } from "@goat2/client/bot-channels";
import type {
  ChannelAttachmentCapability, ChannelBotBinding, ChannelConnectionMode,
  ChannelConnectionStatus, ChannelLinkCodeView, ChannelLinkedUserView, ChannelOAuthStartResult,
  ChannelScope, ChannelScopeOption,
} from "@goat2/contracts-rs";
import { registerSignInReconciler } from "../auth/signInReconcile.ts";
import { useDeadlinePassed } from "../hooks/useDeadline.ts";
import { useWebLocale, useWebT, type WebLocale, type WebTranslationKey } from "../i18n/index.ts";
import { HostErrorText } from "../i18n/HostErrorText";
import { deadlineAfter } from "../lib/clock.ts";
import { Button, Chevron, ErrorLine, FAINT, INK, LINE, MUTED, text } from "../providers/ui.tsx";
import { safeHttpUrl } from "../safeHttpUrl.ts";
import { openExternalUrl } from "../surfaces.ts";
import type { BotChannelHostPort } from "./botChannelHostAdapter.ts";
import { CARD_STYLE, PRIMARY_BUTTON, SECONDARY_BUTTON, StatusPill, type PillTone } from "./projects/styles.tsx";
import { copySlackText } from "./slackManifest.ts";
import { isValidSlackBindingScopeId, isValidSlackChannelId, normalizeSlackChannelId, type SlackBotOption } from "./slackSettingsModel.ts";
import type { SlackHostPort } from "./slackHostAdapter.ts";
import { SlackWorkspaceTools } from "./SlackWorkspaceTools.tsx";
import { SlackScopeNotice } from "./SlackScopeNotice.tsx";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import {
  BORDER, BORDER_STRONG, DANGER, DANGER_BORDER, MONO, SURFACE, SURFACE_MUTED,
  boxStyle, choicePillStyle, codeChipStyle, colGap, disclosureBtnStyle, inputStyle, rowBetween, rowCenter,
} from "./slackSettingsStyles.ts";
import { uiDateTimeFormat } from "../uiDateTime.ts";

export const CHANNEL_STATUS_META: Readonly<Record<ChannelConnectionStatus, { readonly key: WebTranslationKey; readonly tone: PillTone }>> = {
  disabled: { key: "settings.channels.status.off", tone: "muted" },
  connecting: { key: "settings.channels.status.connecting", tone: "info" },
  connected: { key: "settings.channels.status.connected", tone: "ready" },
  reconnecting: { key: "settings.channels.status.reconnecting", tone: "warn" },
  error: { key: "settings.channels.status.error", tone: "danger" },
};

export const CHANNEL_PAGE_SCOPED_STYLES = `
[data-channel-settings-surface] :is(button, input, select, a):focus-visible {
  outline: 2px solid var(--goat2-focus-ring);
  outline-offset: 2px;
}
[data-channel-settings-surface] button:hover:not(:disabled) { filter: brightness(0.97); }
`;

export function openSafeChannelUrl(url: string): void {
  const safeUrl = safeHttpUrl(url);
  if (!safeUrl) return;
  void openExternalUrl(safeUrl).catch(() => {
    if (typeof window !== "undefined") window.open(safeUrl, "_blank", "noopener,noreferrer");
  });
}

export function ChannelStatusPill({ status }: { readonly status: ChannelConnectionStatus }) {
  const t = useWebT();
  const meta = CHANNEL_STATUS_META[status];
  return <StatusPill label={t(meta.key)} tone={meta.tone} dot />;
}

export function ChannelModePill({ platform, mode }: { readonly platform: ChannelPlatform; readonly mode: ChannelConnectionMode }) {
  const t = useWebT();
  const key: WebTranslationKey =
    mode === "oauthManaged"
      ? platform === "telegram" ? "settings.channels.mode.telegramDeepLink" : "settings.channels.mode.oauth"
      : platform === "slack" ? "settings.channels.mode.slackByob"
        : platform === "telegram" ? "settings.channels.mode.telegramByob" : "settings.channels.mode.byob";
  return <StatusPill data-channel-mode-pill={mode} label={t(key)} />;
}

export function ChannelPrimaryButton({ children, onClick, disabled, dataAttr }: {
  readonly children: ReactNode;
  readonly onClick: () => void;
  readonly disabled?: boolean | undefined;
  readonly dataAttr?: Readonly<Record<string, string>> | undefined;
}) {
  const style: CSSProperties = {
    ...PRIMARY_BUTTON,
    backgroundColor: "var(--fg-primary, var(--goat2-ink, #0F0F10))",
    color: "var(--fg-on-primary, var(--goat2-primary-ink, #FFFFFF))",
    borderRadius: "max(1px, calc(var(--radius-control) - 2px))", padding: "7px 14px",
    ...text(13, "var(--fg-on-primary, var(--goat2-primary-ink, #FFFFFF))", 500),
    opacity: disabled ? 0.55 : 1, cursor: disabled ? "default" : "pointer",
  };
  return <button type="button" onClick={onClick} disabled={disabled} {...dataAttr} style={style}>{children}</button>;
}

export function ChannelNotice({ children, tone = "muted", dataAttr }: {
  readonly children: ReactNode;
  readonly tone?: "muted" | "error";
  readonly dataAttr?: Readonly<Record<string, string>> | undefined;
}) {
  return (
    <div
      role={tone === "error" ? "alert" : "status"}
      {...dataAttr}
      style={{
        backgroundColor: "var(--surface-code-well, var(--goat2-surface-subtle, #FAFAFA))",
        border: `1px solid ${tone === "error" ? DANGER_BORDER : BORDER}`, borderRadius: "var(--radius-control)", padding: "10px 14px",
        ...text(12, tone === "error" ? "var(--signal-danger-text, var(--goat2-danger, #D83A3A))" : MUTED),
      }}
    >
      {children}
    </div>
  );
}

export function ChannelLoadingSkeleton() {
  const t = useWebT();
  return (
    <div role="status" aria-busy="true" data-channel-loading="" style={colGap(14)}>
      <div style={text(13, MUTED)}>{t("settings.channels.loading")}</div>
      <div style={CARD_STYLE}>
        <div aria-hidden="true" style={{ width: 180, height: 16, borderRadius: "var(--radius-mark)", backgroundColor: SURFACE_MUTED }} />
        <div aria-hidden="true" style={{ width: "72%", height: 14, borderRadius: "var(--radius-mark)", backgroundColor: SURFACE_MUTED }} />
        <div aria-hidden="true" style={{ width: 140, height: 32, borderRadius: "max(1px, calc(var(--radius-control) - 2px))", backgroundColor: SURFACE_MUTED }} />
      </div>
    </div>
  );
}

export function ChannelCapabilityNote({ platform, capability, botHandle }: {
  readonly platform: ChannelPlatform;
  readonly capability?: ChannelAttachmentCapability | undefined;
  readonly botHandle?: string | undefined;
}) {
  const t = useWebT();
  const handle = botHandle || "@trygoat_ai_bot";
  const body =
    capability?.inboundDirect && capability.outboundDirect
      ? t("settings.channels.capability.fullDirect")
      : platform === "telegram" && (!capability || !capability.inboundDirect)
        ? t("settings.channels.capability.textOnly", { handle })
        : t("settings.channels.capability.inboundOnly");
  return (
    <div
      data-channel-capability={platform}
      style={{
        backgroundColor: "var(--surface-code-well)", borderRadius: "max(1px, calc(var(--radius-control) - 2px))", padding: "8px 12px",
        display: "flex", alignItems: "baseline", gap: 8, flexWrap: "wrap",
      }}
    >
      <span style={text(12, INK, 600)}>{t("settings.channels.capability.label")}</span>
      <span style={text(12, MUTED)}>{body}</span>
    </div>
  );
}

export function ChannelDisclosure({ title, hint, open, onToggle, dataAttr, children }: {
  readonly title: string;
  readonly hint?: string | undefined;
  readonly open: boolean;
  readonly onToggle: () => void;
  readonly dataAttr?: string | undefined;
  readonly children: ReactNode;
}) {
  return (
    <section data-channel-disclosure={dataAttr ?? "advanced"} style={{ ...CARD_STYLE, gap: open ? 14 : 6 }}>
      <div style={colGap(4)}>
        <button type="button" aria-expanded={open} data-channel-disclosure-toggle={dataAttr ?? "advanced"} onClick={onToggle} style={disclosureBtnStyle}>
          <Chevron open={open} />
          <span>{title}</span>
        </button>
        {!open && hint ? <span style={{ ...text(12, MUTED), paddingLeft: 20 }}>{hint}</span> : null}
      </div>
      {open ? <div style={{ borderTop: `1px solid ${LINE}`, paddingTop: 12, ...colGap(12) }}>{children}</div> : null}
    </section>
  );
}

export interface ChannelOAuthPendingBannerProps {
  readonly platform: ChannelPlatform;
  readonly pending: ChannelOAuthStartResult;
  readonly submitting: boolean;
  readonly error: string | null;
  readonly onReconcile: () => void | Promise<void>;
  readonly onCompleteHandoff: (handoffCode: string) => Promise<void>;
  readonly onCancel: () => void;
}

export function ChannelOAuthPendingBanner({
  platform, pending, submitting, error, onReconcile, onCompleteHandoff, onCancel,
}: ChannelOAuthPendingBannerProps) {
  const t = useWebT();
  const id = useId();
  const [handoffCode, setHandoffCode] = useState("");
  const [localError, setLocalError] = useState<string | null>(null);
  const [copyFeedback, setCopyFeedback] = useState<string | null>(null);

  // ratchet-allow react-effect-hooks -- subscribes to window-focus OAuth reconciliation while authorization is pending
  useEffect(() => registerSignInReconciler("channelOAuth", onReconcile, () => true), [onReconcile]);

  const handleSubmit = async () => {
    const trimmed = handoffCode.trim();
    if (!trimmed) { setLocalError(t("settings.channels.oauth.handoffRequired")); return; }
    setLocalError(null);
    await onCompleteHandoff(trimmed);
  };

  const handleCopy = async () => {
    const ok = await copySlackText(pending.authorizeUrl);
    setCopyFeedback(t(ok ? "settings.channels.oauth.copiedLink" : "common.channelsOauthCopyFailed"));
  };

  const handle = pending.deepLinkBotHandle || "@trygoat_ai_bot";
  return (
    <div
      role="status"
      data-channel-oauth-pending={platform}
      style={{
        backgroundColor: "var(--surface-code-well, var(--goat2-surface-subtle, #FAFAFA))",
        border: `1px solid ${BORDER_STRONG}`, borderRadius: "var(--radius-control)", padding: "12px 14px", ...colGap(10),
      }}
    >
      <div style={rowBetween}>
        <div style={colGap(2)}>
          <div style={rowCenter}><StatusPill label={t("settings.channels.oauth.pendingTitle")} tone="info" dot /></div>
          <div style={text(12, MUTED)}>
            {platform === "telegram" ? t("settings.channels.oauth.telegramPendingHint", { handle }) : t("settings.channels.oauth.pendingHint")}
          </div>
        </div>
        <div style={rowCenter}>
          <button type="button" data-oauth-open-again="" disabled={submitting} onClick={() => openSafeChannelUrl(pending.authorizeUrl)} style={SECONDARY_BUTTON}>
            {t("settings.channels.oauth.openAgain")}
          </button>
          <button type="button" data-oauth-copy-link="" disabled={submitting} onClick={() => void handleCopy()} style={SECONDARY_BUTTON}>
            {t("settings.channels.oauth.copyLink")}
          </button>
          <button type="button" data-oauth-cancel="" disabled={submitting} onClick={onCancel} style={SECONDARY_BUTTON}>
            {t("settings.channels.oauth.cancel")}
          </button>
        </div>
      </div>
      {copyFeedback ? <div style={text(12, MUTED)}>{copyFeedback}</div> : null}
      {pending.manualHandoffSupported ? (
        <div style={{ borderTop: `1px solid ${LINE}`, paddingTop: 10, ...colGap(6) }}>
          <label htmlFor={`${id}-handoff`} style={text(12, INK, 500)}>{t("settings.channels.oauth.handoffLabel")}</label>
          <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
            <input
              id={`${id}-handoff`} data-oauth-handoff-input="" type="text" autoComplete="off" spellCheck={false}
              disabled={submitting} value={handoffCode} placeholder={t("settings.channels.oauth.handoffPlaceholder")}
              onChange={(e) => { setLocalError(null); setHandoffCode(e.target.value); }}
              onKeyDown={(e: KeyboardEvent<HTMLInputElement>) => { if (e.key === "Enter" && !isImeComposingEvent(e)) { e.preventDefault(); void handleSubmit(); } }}
              style={{ ...inputStyle(submitting), flex: "1 1 0%", fontFamily: MONO }}
            />
            <ChannelPrimaryButton disabled={submitting} onClick={() => void handleSubmit()} dataAttr={{ "data-oauth-handoff-submit": "" }}>
              {submitting ? t("settings.channels.oauth.handoffSubmitting") : t("settings.channels.oauth.handoffSubmit")}
            </ChannelPrimaryButton>
          </div>
        </div>
      ) : null}
      <ErrorLine error={localError ?? error} />
    </div>
  );
}

export function normalizeChannelScopeId(platform: ChannelPlatform, raw: string): string {
  const trimmed = raw.trim();
  return platform === "slack" ? trimmed.toUpperCase() : trimmed;
}

export function ChannelBotBindingsEditor({ bindings, availableBots, scopeOptions, disabled, platform, onChange }: {
  readonly bindings: readonly ChannelBotBinding[];
  readonly availableBots?: readonly SlackBotOption[] | undefined;
  readonly scopeOptions?: readonly ChannelScopeOption[] | undefined;
  readonly disabled: boolean;
  readonly platform: ChannelPlatform;
  readonly onChange: (next: readonly ChannelBotBinding[]) => void;
}) {
  const t = useWebT();
  const [scopeId, setScopeId] = useState("");
  const [botId, setBotId] = useState(availableBots?.[0]?.id ?? "");
  const [error, setError] = useState<string | null>(null);

  const add = () => {
    const trimmedScope = normalizeChannelScopeId(platform, scopeId);
    const chosenBot = (availableBots && availableBots.length > 0 ? botId || availableBots[0]?.id || "" : botId).trim();
    if (!trimmedScope) return setError(t("settings.channels.bindings.scopeRequired"));
    if (!chosenBot) return setError(t("settings.channels.bindings.botRequired"));
    if (platform === "slack" && !isValidSlackBindingScopeId(normalizeSlackChannelId(trimmedScope))) return setError(t("settings.slack.bindings.invalidChannel"));
    if (bindings.some((b) => normalizeChannelScopeId(platform, b.scopeId) === trimmedScope)) return setError(t("settings.channels.bindings.duplicate"));
    const option = scopeOptions?.find((opt) => normalizeChannelScopeId(platform, opt.id) === trimmedScope);
    setError(null);
    onChange([...bindings, { scopeId: trimmedScope, botId: chosenBot, ...(option ? { label: option.name } : {}) }]);
    setScopeId("");
  };

  const botLabel = (id: string) => availableBots?.find((b) => b.id === id)?.name ?? id;

  return (
    <div data-channel-bindings-editor="" style={colGap(8)}>
      <div style={colGap(2)}>
        <div style={text(13, INK, 500)}>{t("settings.channels.bindings.title")}</div>
        <div style={text(12, MUTED)}>{t("settings.channels.bindings.description")}</div>
      </div>
      {scopeOptions && scopeOptions.length > 0 ? (
        <div style={{ display: "flex", flexWrap: "wrap", gap: 6 }}>
          {scopeOptions.filter((opt) => !bindings.some((b) => normalizeChannelScopeId(platform, b.scopeId) === normalizeChannelScopeId(platform, opt.id))).slice(0, 12).map((opt) => (
            <button
              key={opt.id} type="button" disabled={disabled}
              onClick={() => { setError(null); setScopeId(opt.id); }}
              style={{ ...choicePillStyle(scopeId === opt.id, disabled), padding: "3px 9px", ...text(12, INK, 500) }}
            >
              {opt.name}
            </button>
          ))}
        </div>
      ) : null}
      <div style={rowCenter}>
        <input
          type="text" data-binding-scope-input="" aria-label={t("settings.channels.bindings.scopePlaceholder")}
          placeholder={t("settings.channels.bindings.scopePlaceholder")} disabled={disabled} value={scopeId}
          onChange={(e) => { setError(null); setScopeId(e.target.value); }}
          style={{ ...inputStyle(disabled), flex: "1 1 150px", fontFamily: MONO }}
        />
        {availableBots && availableBots.length > 0 ? (
          <select
            className="goat2-select" data-binding-bot-select="" aria-label={t("settings.channels.bindings.botPlaceholder")}
            disabled={disabled} value={botId || availableBots[0]?.id || ""}
            onChange={(e) => { setError(null); setBotId(e.target.value); }}
            style={{ ...inputStyle(disabled), flex: "1 1 150px", paddingRight: 28, cursor: disabled ? "default" : "pointer" }}
          >
            {availableBots.map((bot) => <option key={bot.id} value={bot.id}>{bot.name}</option>)}
          </select>
        ) : (
          <input
            type="text" data-binding-bot-input="" aria-label={t("settings.channels.bindings.botPlaceholder")}
            placeholder={t("settings.channels.bindings.botPlaceholder")} disabled={disabled} value={botId}
            onChange={(e) => { setError(null); setBotId(e.target.value); }}
            style={{ ...inputStyle(disabled), flex: "1 1 150px", fontFamily: MONO }}
          />
        )}
        <button type="button" data-binding-add="" disabled={disabled} onClick={add} style={SECONDARY_BUTTON}>
          {t("settings.channels.bindings.add")}
        </button>
      </div>
      <ErrorLine error={error} />
      {bindings.length > 0 ? (
        <div role="list" style={{ borderRadius: "max(1px, calc(var(--radius-control) - 2px))", backgroundColor: "var(--surface-code-well)", overflow: "hidden" }}>
          {bindings.map((binding, idx) => (
            <div key={`${binding.scopeId}\0${binding.botId}`} role="listitem" data-channel-binding-row={binding.scopeId}
              style={{ ...rowBetween, padding: "7px 12px", borderBottom: idx < bindings.length - 1 ? `1px solid ${LINE}` : undefined }}>
              <div style={rowCenter}>
                {binding.label ? <span style={text(12, INK, 500)}>{binding.label}</span> : null}
                <span style={{ ...text(12, MUTED, 500), fontFamily: MONO }}>{binding.scopeId}</span>
                <span style={text(12, FAINT)}>→</span>
                <span style={text(12, INK, 500)}>{botLabel(binding.botId)}</span>
              </div>
              <button type="button" disabled={disabled} onClick={() => onChange(bindings.filter((b) => b.scopeId !== binding.scopeId || b.botId !== binding.botId))} style={SECONDARY_BUTTON}>
                {t("settings.channels.bindings.remove")}
              </button>
            </div>
          ))}
        </div>
      ) : (
        <div style={text(12, FAINT)}>{t("settings.channels.bindings.empty")}</div>
      )}
    </div>
  );
}

const COPIED_MS = 2_000;

/** The code's expiry in the reader's language; a time the host sent in another form is shown as it came. */
function formatLinkCodeExpiry(expiresAt: string, locale: WebLocale): string {
  const date = new Date(expiresAt);
  if (Number.isNaN(date.getTime())) return expiresAt;
  return uiDateTimeFormat({ dateStyle: "medium", timeStyle: "short" }, locale).format(date);
}

/** The question asked before a disruptive action, with the way back first. */
function InlineConfirm({ question, busy, confirmLabel, busyLabel, dataAttr, opener, onCancel, onConfirm }: {
  readonly question: string;
  readonly busy: boolean;
  readonly confirmLabel: string;
  readonly busyLabel?: string | undefined;
  readonly dataAttr: Readonly<Record<string, string>>;
  /** The button that asked, by selector in its container: Cancel gives it the keyboard focus back. */
  readonly opener: { readonly within: string; readonly button: string };
  readonly onCancel: () => void;
  readonly onConfirm: () => void;
}) {
  const t = useWebT();
  return (
    <div role="alert" {...dataAttr} style={{ ...rowBetween, ...boxStyle(DANGER_BORDER), boxSizing: "border-box", width: "100%" }}>
      <span style={{ ...text(12, INK), overflowWrap: "anywhere" }}>{question}</span>
      <div style={rowCenter}>
        <button type="button" disabled={busy} style={SECONDARY_BUTTON}
          onClick={(event) => { event.currentTarget.closest(opener.within)?.querySelector<HTMLElement>(opener.button)?.focus(); onCancel(); }}>
          {t("settings.channels.actions.cancel")}
        </button>
        <Button danger disabled={busy} onClick={onConfirm} label={confirmLabel}>{busyLabel ?? confirmLabel}</Button>
      </div>
    </div>
  );
}

export function ChannelLinkedUsersCard({
  platform, mode, linkedUsers, linkCode, generating, unlinkingUserId, error, disabled, onGenerateCode, onUnlinkUser,
}: {
  readonly platform: ChannelPlatform;
  readonly mode?: ChannelConnectionMode | undefined;
  readonly linkedUsers: readonly ChannelLinkedUserView[];
  readonly linkCode: ChannelLinkCodeView | null;
  readonly generating: boolean;
  readonly unlinkingUserId: string | null;
  readonly error: string | null;
  readonly disabled: boolean;
  readonly onGenerateCode: () => void;
  readonly onUnlinkUser: (externalUserId: string) => void;
}) {
  const t = useWebT();
  const locale = useWebLocale();
  const [copyResult, setCopyResult] = useState<{ readonly command: string; readonly ok: boolean; readonly until: number } | null>(null);
  const copyRequest = useRef(0);
  const generateRef = useRef<HTMLButtonElement>(null);
  const [confirmUnlinkUserId, setConfirmUnlinkUserId] = useState<string | null>(null);
  // Gone from the list (unlinked here or elsewhere): a person linked again later is not already half unlinked.
  if (confirmUnlinkUserId !== null && !linkedUsers.some((user) => user.externalUserId === confirmUnlinkUserId)) setConfirmUnlinkUserId(null);
  const command = linkCode
    ? platform === "telegram"
      ? `/start ${linkCode.code}`
      : platform === "discord" && mode === "oauthManaged"
        ? `/link ${linkCode.code}`
        : `link ${linkCode.code}`
    : null;
  const discordLinkHintKey: WebTranslationKey | null =
    platform === "discord"
      ? mode === "oauthManaged"
        ? "settings.channels.discord.linkingManagedHint"
        : "settings.channels.discord.linkingByobHint"
      : null;
  // Kept with the command it copied, so a new code starts clean. "Copied" passes; a failure stays until the next try.
  const shownCopy = copyResult?.command === command ? copyResult : null;
  const copyExpired = useDeadlinePassed(shownCopy?.ok ? shownCopy.until : null);
  const copied = shownCopy?.ok === true && !copyExpired;
  const copyCommand = async () => {
    if (!command) return;
    const request = ++copyRequest.current;
    if (shownCopy?.ok === false) setCopyResult(null);
    const ok = await copySlackText(command);
    if (copyRequest.current === request) setCopyResult({ command, ok, until: deadlineAfter(COPIED_MS) });
  };

  return (
    <div data-channel-linked-users="" style={colGap(8)}>
      <div style={rowBetween}>
        <div style={rowCenter}>
          <span style={text(13, INK, 500)}>{t("settings.channels.linking.title")}</span>
          <StatusPill label={t("settings.channels.linking.count", { count: linkedUsers.length })} tone="muted" />
        </div>
        <button ref={generateRef} type="button" data-channel-generate-link-code="" disabled={disabled || generating} onClick={onGenerateCode} style={SECONDARY_BUTTON}>
          {generating ? t("settings.channels.linking.generating") : t("settings.channels.linking.generate")}
        </button>
      </div>
      {linkCode && command ? (
        <div role="status" data-channel-link-code="" style={{ ...boxStyle(BORDER_STRONG), ...colGap(6) }}>
          <div style={rowBetween}>
            <span style={text(12, INK, 500)}>{t("settings.channels.linking.codeTitle")}</span>
            <span style={{ ...text(12, MUTED), fontVariantNumeric: "tabular-nums" }}>{t("settings.channels.linking.expires", { time: formatLinkCodeExpiry(linkCode.expiresAt, locale) })}</span>
          </div>
          <div style={rowCenter}>
            <code data-channel-link-command="" style={{ ...codeChipStyle, fontSize: 13, fontWeight: 600, padding: "3px 8px" }}>{command}</code>
            <button type="button" onClick={() => void copyCommand()} style={SECONDARY_BUTTON}>
              {copied ? t("settings.channels.linking.copiedCommand") : t("settings.channels.linking.copyCommand")}
            </button>
            {linkCode.deepLinkUrl ? (
              <button type="button" onClick={() => openSafeChannelUrl(linkCode.deepLinkUrl ?? "")} style={SECONDARY_BUTTON}>
                {t("settings.channels.linking.openDeepLink")}
              </button>
            ) : null}
          </div>
          {shownCopy?.ok === false ? (
            <div role="alert" data-channel-link-copy-failed="" style={text(12, DANGER)}>{t("common.channelsOauthCopyFailed")}</div>
          ) : null}
          {discordLinkHintKey ? (
            <div data-discord-link-hint="" style={text(12, MUTED)}>
              {t(discordLinkHintKey)}
            </div>
          ) : null}
        </div>
      ) : null}
      <ErrorLine error={error} />
      {linkedUsers.length > 0 ? (
        <div role="list" style={{ borderRadius: "max(1px, calc(var(--radius-control) - 2px))", backgroundColor: "var(--surface-code-well)", overflow: "hidden" }}>
          {linkedUsers.map((user, idx) => (
            <div key={user.externalUserId} role="listitem" data-linked-channel-user={user.externalUserId}
              style={{ ...rowBetween, padding: "7px 12px", borderBottom: idx < linkedUsers.length - 1 ? `1px solid ${LINE}` : undefined }}>
              <div style={rowCenter}>
                {user.displayName ? <span style={text(13, INK, 500)}>{user.displayName}</span> : null}
                <span style={{ ...text(12, MUTED), fontFamily: MONO }}>{user.externalUserId}</span>
              </div>
              <Button danger disabled={disabled || unlinkingUserId !== null} onClick={() => setConfirmUnlinkUserId(user.externalUserId)} label={t("settings.channels.linking.unlink")}>
                {unlinkingUserId === user.externalUserId ? t("settings.channels.linking.unlinking") : t("settings.channels.linking.unlink")}
              </Button>
              {confirmUnlinkUserId === user.externalUserId ? (
                <InlineConfirm
                  dataAttr={{ "data-channel-unlink-confirm": user.externalUserId }} busy={disabled || unlinkingUserId !== null}
                  question={t("settings.channels.linking.unlinkConfirm", { name: user.displayName || user.externalUserId })}
                  opener={{ within: '[role="listitem"]', button: "button" }}
                  confirmLabel={t("settings.channels.linking.unlink")} onCancel={() => setConfirmUnlinkUserId(null)}
                  onConfirm={() => { generateRef.current?.focus(); setConfirmUnlinkUserId(null); onUnlinkUser(user.externalUserId); }}
                />
              ) : null}
            </div>
          ))}
        </div>
      ) : (
        <div style={text(12, FAINT)}>{t("settings.channels.linking.empty")}</div>
      )}
    </div>
  );
}

export interface ChannelConnectionItemProps {
  readonly slackPort?: SlackHostPort | null | undefined;
  readonly connection: ChannelConnectionConfig;
  readonly port: BotChannelHostPort;
  readonly availableBots?: readonly SlackBotOption[] | undefined;
  readonly onUpdated: (connection: ChannelConnectionConfig) => void;
  readonly onRemoved: (connectionId: string, remoteRevokeWarning?: string) => void;
  readonly onReauthorize?: ((connectionId: string) => void) | undefined;
}

function ChannelOwnerTools({ connection }: { readonly connection: ChannelConnectionConfig }) {
  const t = useWebT();
  const telegram = connection.platform === "telegram";
  const managed = connection.mode === "oauthManaged";
  const bound = Boolean(connection.externalScopeId);
  // The routing editor has unsaved state. Only describe the scope returned by the host.
  const scope = () => {
    if (managed && !bound) return t("settings.channels.tools.unbound");
    if (connection.channelScope === "listed") {
      return t(telegram ? "settings.channels.tools.listedChats" : "settings.channels.tools.listedChannels", {
        count: connection.allowedScopeIds.length,
      });
    }
    if (telegram) return t(managed ? "settings.channels.tools.thisChat" : "settings.channels.tools.knownChats");
    return t(bound ? "settings.channels.tools.thisServer" : "settings.channels.tools.joinedServers");
  };
  const files = () => {
    if (managed) return t(telegram ? "settings.channels.tools.telegramFiles" : "settings.channels.tools.discordFiles");
    const { inboundDirect, outboundDirect } = connection.attachmentCapability;
    if (!inboundDirect || !outboundDirect) return t("settings.channels.tools.filesUnavailable");
    // The agent upload limit in goat2-host-channels/src/channel_tools.rs applies only to BYOB uploads.
    return <>{t("settings.channels.capability.fullDirect")} {t("settings.channels.tools.uploadLimit", { mib: 10 })}</>;
  };
  return (
    <dl style={{ ...colGap(6), margin: 0, ...text(12, MUTED) }}>
      <div data-channel-owner-tools={connection.platform}>
        <dt style={text(12, INK, 600)}>{t("settings.channels.tools.owner")}</dt>
        <dd style={{ margin: 0 }}>{scope()}{telegram ? <> · {t("settings.channels.tools.history")}</> : null}</dd>
      </div>
      <div data-channel-capability={connection.platform}>
        <dt style={text(12, INK, 600)}>{t("settings.channels.capability.label")}</dt>
        <dd style={{ margin: 0 }}>{files()}</dd>
      </div>
    </dl>
  );
}

export function ChannelConnectionCard({
  connection, port, slackPort, availableBots, onUpdated, onRemoved, onReauthorize,
}: ChannelConnectionItemProps) {
  const t = useWebT();
  const [busyAction, setBusyAction] = useState<"ping" | "reconnect" | "disconnect" | "remove" | "save" | "tools" | null>(null);
  const [feedback, setFeedback] = useState<{ readonly tone: "neutral" | "error"; readonly text: string } | null>(null);
  const [confirming, setConfirming] = useState<"disconnect" | "remove" | null>(null);
  const [routingOpen, setRoutingOpen] = useState(false);
  const [scope, setScope] = useState<ChannelScope>(connection.channelScope);
  const [allowedIds, setAllowedIds] = useState<readonly string[]>(connection.allowedScopeIds);
  const [allowedInput, setAllowedInput] = useState("");
  const [bindings, setBindings] = useState<readonly ChannelBotBinding[]>(connection.botBindings);
  const [linkedUsers, setLinkedUsers] = useState<readonly ChannelLinkedUserView[]>([]);
  const [scopeOptions, setScopeOptions] = useState<readonly ChannelScopeOption[]>([]);
  const [linkCode, setLinkCode] = useState<ChannelLinkCodeView | null>(null);
  const [generatingCode, setGeneratingCode] = useState(false);
  const [unlinkingUserId, setUnlinkingUserId] = useState<string | null>(null);
  const [linkingError, setLinkingError] = useState<string | null>(null);

  const label = connection.displayName?.trim() || connection.botHandle?.trim() || connection.externalScopeId || connection.connectionId;
  const busy = busyAction !== null;
  const alreadyOff = !connection.enabled && connection.status === "disabled";
  // Turned off here or elsewhere: the question is answered, and must not come back when the connection does.
  if (confirming === "disconnect" && alreadyOff) setConfirming(null);

  const toggleRouting = async () => {
    const nextOpen = !routingOpen;
    setRoutingOpen(nextOpen);
    if (!nextOpen) return;
    setScope(connection.channelScope);
    setAllowedIds(connection.allowedScopeIds);
    setBindings(connection.botBindings);
    try { setLinkedUsers((await port.getConnection(connection.platform, connection.connectionId)).linkedUsers); } catch { /* keep cached */ }
    try { setScopeOptions(await port.listScopes(connection.platform, connection.connectionId)); } catch { /* manual fallback */ }
  };

  const runAction = async (kind: "ping" | "reconnect" | "disconnect" | "remove") => {
    setBusyAction(kind);
    setFeedback(null);
    try {
      if (kind === "ping") {
        const res = await port.testPing(connection.platform, connection.connectionId);
        if (res.connection) onUpdated(res.connection);
        setFeedback({
          tone: res.ping.ok ? "neutral" : "error",
          text: res.ping.ok
            ? res.ping.latencyMs !== undefined ? t("settings.channels.actions.pingOk", { ms: res.ping.latencyMs }) : t("settings.channels.actions.pingOkNoMs")
            : res.ping.message || t("settings.channels.actions.pingFailed"),
        });
      } else if (kind === "reconnect" || kind === "disconnect") {
        const res = kind === "reconnect"
          ? await port.reconnect(connection.platform, connection.connectionId)
          : await port.disconnect(connection.platform, connection.connectionId);
        onUpdated(res.connection);
        setLinkedUsers(res.linkedUsers);
        setConfirming(null);
        setFeedback({ tone: "neutral", text: t(kind === "reconnect" ? "settings.channels.actions.reconnected" : "settings.channels.actions.disconnected") });
      } else {
        const res = await port.removeConnection(connection.platform, connection.connectionId);
        onRemoved(res.connectionId, res.remoteRevokeWarning);
      }
    } catch (error: unknown) {
      setFeedback({ tone: "error", text: error instanceof Error && error.message ? error.message : t("settings.channels.actions.failed") });
    }
    setBusyAction(null);
  };

  const saveRouting = async () => {
    if (connection.platform === "slack" && scope === "listed" && allowedIds.length === 0) {
      setFeedback({ tone: "error", text: t("settings.slack.validation.channelRequired") });
      return;
    }
    setBusyAction("save");
    setFeedback(null);
    try {
      const res = await port.updateRouting({
        platform: connection.platform, connectionId: connection.connectionId,
        channelScope: scope, allowedScopeIds: allowedIds, botBindings: bindings,
      });
      onUpdated(res.connection);
      setLinkedUsers(res.linkedUsers);
      setFeedback({ tone: "neutral", text: t("settings.channels.routing.saved") });
    } catch (error: unknown) {
      setFeedback({ tone: "error", text: error instanceof Error && error.message ? error.message : t("settings.channels.routing.saveFailed") });
    }
    setBusyAction(null);
  };

  const generateLinkCode = async () => {
    setGeneratingCode(true);
    setLinkingError(null);
    try { setLinkCode(await port.issueLinkCode(connection.platform, connection.connectionId)); }
    catch (error: unknown) { setLinkingError(error instanceof Error && error.message ? error.message : t("settings.channels.linking.generateFailed")); }
    setGeneratingCode(false);
  };

  const unlinkUser = async (externalUserId: string) => {
    setUnlinkingUserId(externalUserId);
    setLinkingError(null);
    try {
      const res = await port.unlinkUser(connection.platform, connection.connectionId, externalUserId);
      onUpdated(res.connection);
      setLinkedUsers(res.linkedUsers);
    } catch (error: unknown) {
      setLinkingError(error instanceof Error && error.message ? error.message : t("settings.channels.linking.unlinkFailed"));
    }
    setUnlinkingUserId(null);
  };

  const addAllowedId = () => {
    const trimmed = normalizeChannelScopeId(connection.platform, allowedInput);
    if (!trimmed) return;
    if (connection.platform === "slack" && !isValidSlackChannelId(normalizeSlackChannelId(trimmed))) {
      setFeedback({ tone: "error", text: t("settings.slack.allowlist.invalidIds", { ids: trimmed }) });
      return;
    }
    if (!allowedIds.some((id) => normalizeChannelScopeId(connection.platform, id) === trimmed)) setAllowedIds([...allowedIds, trimmed]);
    setFeedback(null);
    setAllowedInput("");
  };

  const isTg = connection.platform === "telegram";
  const scopeLabelKey: WebTranslationKey = isTg ? "settings.channels.telegram.scopeLabel" : "settings.channels.routing.scopeLabel";
  const scopeAllKey: WebTranslationKey = isTg ? "settings.channels.telegram.scopeAll" : "settings.channels.routing.scopeAll";
  const scopeListedKey: WebTranslationKey = isTg ? "settings.channels.telegram.scopeListed" : "settings.channels.routing.scopeListed";

  return (
    <article data-channel-connection={connection.connectionId} data-channel-platform={connection.platform} style={CARD_STYLE}>
      <div style={rowBetween}>
        <div style={{ ...colGap(3), minWidth: 0 }}>
          <div style={rowCenter}>
            {connection.platform === "slack" ? <span style={text(14, INK, 600)}>{label}</span> : (
              <bdi style={{ ...text(14, INK, 600), overflowWrap: "anywhere" }}>{label}</bdi>
            )}
            <ChannelModePill platform={connection.platform} mode={connection.mode} />
          </div>
          {connection.platform === "slack" ? (
            <div style={rowCenter}>
              {connection.externalScopeId && connection.externalScopeId !== label ? <span style={{ ...text(12, MUTED), fontFamily: MONO }}>{connection.externalScopeId}</span> : null}
              {connection.botHandle && connection.botHandle !== label ? <span style={{ ...text(12, MUTED), fontFamily: MONO }}>{connection.botHandle}</span> : null}
              <span style={text(12, MUTED)}>{t(connection.authMode === "linked" ? "settings.slack.authMode.linked.heading" : "settings.slack.authMode.workspace.heading")}</span>
            </div>
          ) : (
            <div style={{ ...rowCenter, ...text(12, MUTED), overflowWrap: "anywhere" }}>
              {connection.botHandle && connection.botHandle.trim() !== label ? <bdi>{connection.botHandle}</bdi> : null}
              {connection.externalScopeId ? (
                <span>{t(isTg ? "settings.channels.tools.chatId" : "settings.channels.tools.serverId")} <bdi dir="ltr" style={{ fontFamily: MONO }}>{connection.externalScopeId}</bdi></span>
              ) : null}
              <span>{t("settings.channels.tools.connectionId")} <bdi dir="ltr" style={{ fontFamily: MONO }}>{connection.connectionId}</bdi></span>
            </div>
          )}
        </div>
        <ChannelStatusPill status={connection.status} />
      </div>

      {connection.platform === "slack" && connection.channelScope === "listed" ? (
        <div style={{ ...rowCenter, ...text(12, MUTED), overflowWrap: "anywhere" }}>
          <span>{t("settings.slack.allowlist.label")}</span>
          {connection.allowedScopeIds.length ? connection.allowedScopeIds.map((id) => (
            <span key={id} style={codeChipStyle}>{id}</span>
          )) : t("settings.slack.allowlist.empty")}
        </div>
      ) : null}
      {connection.platform === "slack" ? <SlackScopeNotice report={connection.scopeReport} managed={connection.mode === "oauthManaged"} /> : null}
      {connection.platform === "slack" ? (
        <ChannelCapabilityNote platform={connection.platform} capability={connection.attachmentCapability} botHandle={connection.botHandle} />
      ) : (
        <ChannelOwnerTools connection={connection} />
      )}
      {connection.lastError ? <ChannelNotice tone="error" dataAttr={{ "data-channel-connection-error": "" }}><HostErrorText message={connection.lastError} /></ChannelNotice> : null}
      {connection.remoteRevokeWarning ? <ChannelNotice tone="muted">{connection.remoteRevokeWarning}</ChannelNotice> : null}

      <div style={rowBetween}>
        <div style={rowCenter}>
          <button type="button" data-channel-action="ping" disabled={busy} onClick={() => void runAction("ping")} style={SECONDARY_BUTTON}>
            {busyAction === "ping" ? t("settings.channels.actions.testing") : t("settings.channels.actions.testPing")}
          </button>
          {connection.mode === "oauthManaged" && onReauthorize ? (
            <button type="button" data-channel-action="reauthorize" disabled={busy} onClick={() => onReauthorize(connection.connectionId)} style={SECONDARY_BUTTON}>
              {t("settings.channels.actions.reauthorize")}
            </button>
          ) : null}
          <button type="button" data-channel-action="reconnect" disabled={busy} onClick={() => void runAction("reconnect")} style={SECONDARY_BUTTON}>
            {busyAction === "reconnect" ? t("settings.channels.actions.reconnecting") : t("settings.channels.actions.reconnect")}
          </button>
          <button type="button" data-channel-action="disconnect" disabled={busy || alreadyOff} onClick={() => setConfirming("disconnect")} style={SECONDARY_BUTTON}>
            {busyAction === "disconnect" ? t("settings.channels.actions.disconnecting") : t("settings.channels.actions.disconnect")}
          </button>
          <button type="button" data-channel-action="routing" aria-expanded={routingOpen} disabled={busy} onClick={() => void toggleRouting()} style={SECONDARY_BUTTON}>
            {routingOpen ? t("settings.channels.routing.toggleHide") : t("settings.channels.routing.toggleShow")}
          </button>
        </div>
        <Button danger disabled={busy} onClick={() => setConfirming("remove")} label={t("settings.channels.actions.remove")}>
          {t("settings.channels.actions.remove")}
        </Button>
      </div>

      {confirming === "disconnect" ? (
        <InlineConfirm
          dataAttr={{ "data-channel-disconnect-confirm": connection.connectionId }} busy={busy}
          opener={{ within: "article", button: '[data-channel-action="disconnect"]' }}
          question={t("settings.channels.actions.disconnectConfirm", { name: label })} confirmLabel={t("settings.channels.actions.disconnect")}
          busyLabel={busyAction === "disconnect" ? t("settings.channels.actions.disconnecting") : undefined}
          onCancel={() => setConfirming(null)} onConfirm={() => void runAction("disconnect")}
        />
      ) : confirming === "remove" ? (
        <InlineConfirm
          dataAttr={{ "data-channel-remove-confirm": connection.connectionId }} busy={busy}
          opener={{ within: "article", button: "[data-danger-button]" }}
          question={t("settings.channels.actions.removeConfirm", { name: label })} confirmLabel={t("settings.channels.actions.removeConfirmButton")}
          busyLabel={busyAction === "remove" ? t("settings.channels.actions.removing") : undefined}
          onCancel={() => setConfirming(null)} onConfirm={() => void runAction("remove")}
        />
      ) : null}

      {feedback ? (
        <div role={feedback.tone === "error" ? "alert" : "status"} data-channel-action-feedback="" style={text(12, feedback.tone === "error" ? DANGER : MUTED)}>
          {feedback.text}
        </div>
      ) : null}

      {connection.platform === "slack" && connection.slackToolOptIns !== undefined ? (
        <SlackWorkspaceTools
          workspace={connection} port={slackPort} disabled={busy}
          onSaving={(saving) => setBusyAction(saving ? "tools" : null)} onUpdated={onUpdated}
        />
      ) : null}

      {routingOpen ? (
        <div data-channel-routing-panel={connection.connectionId} style={{ borderTop: `1px solid ${LINE}`, paddingTop: 12, ...colGap(14) }}>
          <div style={colGap(8)}>
            <div style={text(13, INK, 500)}>{t(scopeLabelKey)}</div>
            <div role="radiogroup" aria-label={t(scopeLabelKey)} className="goat2-segmented" style={{ alignSelf: "flex-start", flexWrap: "wrap" }}>
              {(["all", "listed"] as const).map((option) => (
                <button key={option} type="button" role="radio" aria-checked={scope === option} disabled={busy}
                  data-scope-option={option} onClick={() => setScope(option)} className="goat2-segment">
                  {t(option === "all" ? scopeAllKey : scopeListedKey)}
                </button>
              ))}
            </div>
            {scope === "listed" ? (
              <div style={colGap(6)}>
                <div style={rowCenter}>
                  <input type="text" placeholder={t("settings.channels.routing.allowedPlaceholder")} value={allowedInput}
                    disabled={busy} onChange={(e) => setAllowedInput(e.target.value)}
                    style={{ ...inputStyle(busy), flex: "1 1 180px", fontFamily: MONO }} />
                  <button type="button" disabled={busy} onClick={addAllowedId} style={SECONDARY_BUTTON}>{t("settings.channels.routing.allowedAdd")}</button>
                </div>
                {allowedIds.length > 0 ? (
                  <div style={{ display: "flex", flexWrap: "wrap", gap: 6 }}>
                    {allowedIds.map((id) => (
                      <span key={id} style={{ display: "inline-flex", alignItems: "center", gap: 6, padding: "3px 8px", borderRadius: "var(--radius-mark)", border: `1px solid ${BORDER_STRONG}`, backgroundColor: SURFACE, ...text(12, INK, 500), fontFamily: MONO }}>
                        {id}
                        <button type="button" disabled={busy} aria-label={t("settings.channels.bindings.remove")} onClick={() => setAllowedIds(allowedIds.filter((item) => item !== id))} style={{ all: "unset", cursor: "pointer", ...text(12, MUTED, 600) }}>×</button>
                      </span>
                    ))}
                  </div>
                ) : <div style={text(12, FAINT)}>{t("settings.channels.routing.allowedEmpty")}</div>}
              </div>
            ) : null}
          </div>
          <div style={{ borderTop: `1px solid ${LINE}`, paddingTop: 12 }}>
            <ChannelBotBindingsEditor bindings={bindings} availableBots={availableBots} scopeOptions={scopeOptions} disabled={busy} platform={connection.platform} onChange={setBindings} />
          </div>
          <div style={{ display: "flex", justifyContent: "flex-end" }}>
            <ChannelPrimaryButton disabled={busy} onClick={() => void saveRouting()} dataAttr={{ "data-channel-save-routing": "" }}>
              {busyAction === "save" ? t("settings.channels.routing.saving") : t("settings.channels.routing.save")}
            </ChannelPrimaryButton>
          </div>
          <div style={{ borderTop: `1px solid ${LINE}`, paddingTop: 12 }}>
            <ChannelLinkedUsersCard
              platform={connection.platform} mode={connection.mode} linkedUsers={linkedUsers} linkCode={linkCode} generating={generatingCode}
              unlinkingUserId={unlinkingUserId} error={linkingError} disabled={busy}
              onGenerateCode={() => void generateLinkCode()} onUnlinkUser={(userId) => void unlinkUser(userId)}
            />
          </div>
        </div>
      ) : null}
    </article>
  );
}

export interface ChannelByobConnectionsListProps {
  readonly platform: ChannelPlatform;
  readonly connections: readonly ChannelConnectionConfig[];
  readonly selectedConnectionId: string | null;
  readonly disabled?: boolean | undefined;
  readonly onSelectEdit: (connectionId: string) => void;
  readonly onAddAnother: () => void;
  readonly onRemove: (connectionId: string) => Promise<void>;
}

export function ChannelByobConnectionsList({
  platform,
  connections,
  selectedConnectionId,
  disabled = false,
  onSelectEdit,
  onAddAnother,
  onRemove,
}: ChannelByobConnectionsListProps): ReactNode {
  const t = useWebT();
  const [confirmRemoveId, setConfirmRemoveId] = useState<string | null>(null);
  const [removingId, setRemovingId] = useState<string | null>(null);

  if (connections.length === 0) return null;

  const handleConfirmRemove = async (connectionId: string) => {
    setRemovingId(connectionId);
    try {
      await onRemove(connectionId);
      setConfirmRemoveId(null);
    } catch {
      // Errors are surfaced by the parent page.
    }
    setRemovingId(null);
  };

  return (
    <div data-byob-connections-list={platform} style={colGap(8)}>
      <div style={rowBetween}>
        <span style={text(13, INK, 500)}>{t("settings.channels.byob.listHeading")}</span>
        <button
          type="button"
          data-byob-add-another={platform}
          disabled={disabled || removingId !== null}
          onClick={onAddAnother}
          style={SECONDARY_BUTTON}
        >
          {t("settings.channels.byob.addAnother")}
        </button>
      </div>
      <div
        role="list"
        style={{
          borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
          backgroundColor: "var(--surface-code-well)",
          overflow: "hidden",
        }}
      >
        {connections.map((conn, idx) => {
          const isEditing = selectedConnectionId === conn.connectionId;
          const label = conn.displayName || conn.botHandle || conn.connectionId;
          const isConfirming = confirmRemoveId === conn.connectionId;
          const rowBusy = disabled || removingId === conn.connectionId;
          return (
            <div
              key={conn.connectionId}
              role="listitem"
              data-byob-connection-row={conn.connectionId}
              style={{
                ...colGap(8),
                padding: "9px 12px",
                borderBottom: idx < connections.length - 1 ? `1px solid ${LINE}` : undefined,
                backgroundColor: isEditing ? SURFACE_MUTED : SURFACE,
              }}
            >
              <div style={rowBetween}>
                <div style={{ ...rowCenter, minWidth: 0 }}>
                  <span style={text(13, INK, 500)}>{label}</span>
                  {conn.botHandle && conn.botHandle !== label ? (
                    <span style={{ ...text(12, MUTED), fontFamily: MONO }}>{conn.botHandle}</span>
                  ) : null}
                  <ChannelStatusPill status={conn.status} />
                </div>
                <div style={rowCenter}>
                  <button
                    type="button"
                    data-byob-edit={conn.connectionId}
                    disabled={rowBusy}
                    onClick={() => onSelectEdit(conn.connectionId)}
                    style={SECONDARY_BUTTON}
                  >
                    {t("settings.channels.byob.edit")}
                  </button>
                  <Button
                    danger
                    disabled={rowBusy}
                    onClick={() => setConfirmRemoveId(conn.connectionId)}
                    label={t("settings.channels.byob.remove")}
                  >
                    {t("settings.channels.byob.remove")}
                  </Button>
                </div>
              </div>
              {isConfirming ? (
                <div style={{ ...rowBetween, ...boxStyle(DANGER_BORDER) }}>
                  <span style={text(12, INK)}>{t("settings.channels.byob.removeConfirm")}</span>
                  <div style={rowCenter}>
                    <button
                      type="button"
                      disabled={rowBusy}
                      onClick={() => setConfirmRemoveId(null)}
                      style={SECONDARY_BUTTON}
                    >
                      {t("settings.channels.actions.cancel")}
                    </button>
                    <Button
                      danger
                      disabled={rowBusy}
                      onClick={() => void handleConfirmRemove(conn.connectionId)}
                      label={t("settings.channels.byob.remove")}
                    >
                      {t("settings.channels.byob.remove")}
                    </Button>
                  </div>
                </div>
              ) : null}
            </div>
          );
        })}
      </div>
    </div>
  );
}
