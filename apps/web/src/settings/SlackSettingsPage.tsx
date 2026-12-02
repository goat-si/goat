import { useId, useRef, useState, type CSSProperties, type KeyboardEvent, type ReactNode } from "react";
import { useWebT } from "../i18n/index.ts";
import { Button, Chevron, DotMark, ErrorLine, FAINT, FONT, INK, LINE, MUTED, Section, Toggle, text } from "../providers/ui.tsx";
import { useHostSlackSettings, type UseHostSlackSettingsOptions } from "./slackHostAdapter.ts";
import {
  AUTH_MODE_OPTIONS, EMPTY_CREDS, EMPTY_REVEALED, SCOPE_OPTIONS, SLACK_BOT_BINDING_LIMIT, STATUS_META, UNLINKED_MODE_OPTIONS,
  appendBotBinding, baselineFromConfig, buildCredentialsPatch, createEmptySlackSession, errorMessageOf, formatSlackConnectionError,
  formatSlackDeliveryError, formatSlackPingFeedback, hasTypedCredentials, isKnownRuntimeMode, liveStatusFromConfig,
  mergeAllowedChannelIds, sameEditableSettings, settingsKeyFromConfig, validateSlackSettingsDraft,
  type EditableSettings, type SlackAuthMode, type SlackCredentialsDraft, type SlackFormSessionState, type SlackLinkCodeResult,
  type SlackLinkedUser, type SlackSettingsPageProps, type TypedCredentials, type WebTranslate,
} from "./slackSettingsModel.ts";

export {
  DEFAULT_SLACK_AUTH_MODE, DEFAULT_SLACK_UNLINKED_RUNTIME_MODE, SETTINGS_SLACK_PATH, SLACK_BOT_BINDING_LIMIT,
  formatSlackConnectionError, formatSlackDeliveryError, isValidSlackChannelId, normalizeSlackChannelId,
} from "./slackSettingsModel.ts";

export type {
  RuntimeMode, SlackAuthMode, SlackBotBinding, SlackBotOption, SlackChannelScope, SlackConnectionConfig,
  SlackConnectionStatus, SlackCredentialsDraft, SlackDeliveryError, SlackLeaseState, SlackLinkCodeResult,
  SlackLinkedUser, SlackPingResult, SlackSettingsPageProps, SlackSettingsSavePayload, SlackUnlinkedRuntimeMode,
} from "./slackSettingsModel.ts";

const MONO = '"SF Mono", ui-monospace, SFMono-Regular, Menlo, monospace';
const SURFACE = "var(--goat2-surface, #FFFFFF)";
const SURFACE_SUBTLE = "var(--goat2-surface-subtle, #FAFAFA)";
const SURFACE_MUTED = "var(--goat2-surface-muted, #F3F3F3)";
const BORDER = "var(--goat2-border, #ECECEC)";
const BORDER_STRONG = "var(--goat2-border-strong, #DFDFDF)";
const DANGER = "var(--goat2-danger, #D83A3A)";
const DANGER_BORDER = "var(--goat2-danger-border, #F2C9C9)";
const WARN = "var(--goat2-status-warn, #C27A0E)";

const SCOPED_STYLES = `
[data-settings-page="slack"] :is(button, input, select, [role="switch"], [role="radio"], a):focus-visible {
  outline: 2px solid var(--goat2-focus-ring, #2F6FED) !important;
  outline-offset: 2px !important;
}
[data-settings-page="slack"] button:not([data-danger-button]):hover:not(:disabled) {
  background-color: var(--goat2-surface-hover, color-mix(in srgb, var(--goat2-ink, currentColor) 6%, transparent));
}
[data-settings-page="slack"] [data-danger-button]:hover:not(:disabled) {
  background-color: color-mix(in srgb, var(--goat2-danger, #D83A3A) 8%, transparent);
}`;

const rowBetween: CSSProperties = { display: "flex", alignItems: "center", justifyContent: "space-between", gap: 12, flexWrap: "wrap" };
const rowCenter: CSSProperties = { display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" };
const colGap = (gap: number): CSSProperties => ({ display: "flex", flexDirection: "column", gap });
const cardStyle: CSSProperties = { backgroundColor: SURFACE_SUBTLE, border: `1px solid ${BORDER}`, borderRadius: 12, padding: 16, ...colGap(12) };
const boxStyle = (borderColor = BORDER): CSSProperties => ({ padding: "10px 12px", borderRadius: 8, border: `1px solid ${borderColor}`, backgroundColor: SURFACE });
const inputStyle = (disabled?: boolean): CSSProperties => ({
  boxSizing: "border-box", width: "100%", height: 34, paddingInline: 10, borderRadius: 8,
  border: `1px solid ${BORDER_STRONG}`, backgroundColor: disabled ? SURFACE_SUBTLE : SURFACE, ...text(13, INK), opacity: disabled ? 0.65 : 1,
});
const pillStyle = (tone: "neutral" | "subtle" = "neutral"): CSSProperties => ({
  display: "inline-flex", alignItems: "center", height: 22, paddingInline: 8, borderRadius: 6,
  backgroundColor: tone === "neutral" ? SURFACE_MUTED : SURFACE, border: `1px solid ${BORDER}`, ...text(12, MUTED, 500), whiteSpace: "nowrap",
});
const codeChipStyle: CSSProperties = {
  fontFamily: MONO, fontSize: 12, color: INK, backgroundColor: SURFACE_MUTED,
  border: `1px solid ${BORDER}`, borderRadius: 5, padding: "1px 6px",
};
const disclosureBtnStyle: CSSProperties = { all: "unset", display: "inline-flex", alignItems: "center", gap: 6, cursor: "pointer", borderRadius: 6, ...text(13, INK, 500) };

function handleRovingRadioKeyDown<T extends string>(
  event: KeyboardEvent<HTMLButtonElement>,
  options: ReadonlyArray<{ readonly value: T }>,
  currentIndex: number,
  disabled: boolean,
  refs: ReadonlyArray<HTMLButtonElement | null>,
  onSelect: (value: T) => void,
): void {
  if (disabled || options.length === 0) return;
  let nextIndex: number | null = null;
  if (event.key === "ArrowDown" || event.key === "ArrowRight") nextIndex = (currentIndex + 1) % options.length;
  else if (event.key === "ArrowUp" || event.key === "ArrowLeft") nextIndex = (currentIndex - 1 + options.length) % options.length;
  else if (event.key === "Home") nextIndex = 0;
  else if (event.key === "End") nextIndex = options.length - 1;
  if (nextIndex === null) return;
  event.preventDefault();
  const nextOption = options[nextIndex];
  if (!nextOption) return;
  onSelect(nextOption.value);
  refs[nextIndex]?.focus();
}

function SkeletonBlock({ width, height }: { readonly width: string | number; readonly height: number }) {
  return <div aria-hidden="true" style={{ width, height, borderRadius: 6, backgroundColor: SURFACE_MUTED }} />;
}

function SlackLoadingSkeleton({ webT }: { readonly webT: WebTranslate }) {
  return (
    <div role="status" aria-busy="true" aria-label={webT("settings.slack.loadingAria")} data-slack-loading="" style={colGap(16)}>
      <div style={text(13, MUTED)}>{webT("settings.slack.loadingText")}</div>
      <div style={cardStyle}>
        <div style={rowBetween}><SkeletonBlock width={140} height={18} /><SkeletonBlock width={36} height={18} /></div>
        <SkeletonBlock width="70%" height={14} />
        <div style={rowCenter}><SkeletonBlock width={84} height={28} /><SkeletonBlock width={84} height={28} /></div>
      </div>
      <div style={cardStyle}><SkeletonBlock width={180} height={16} /><SkeletonBlock width="100%" height={56} /><SkeletonBlock width="100%" height={56} /></div>
      <div style={cardStyle}><SkeletonBlock width={150} height={16} /><SkeletonBlock width="100%" height={34} /><SkeletonBlock width="100%" height={34} /></div>
    </div>
  );
}

interface CredentialFieldProps {
  readonly id: string;
  readonly fieldKey: keyof TypedCredentials;
  readonly label: string;
  readonly description: string;
  readonly stored: boolean;
  readonly placeholder: string;
  readonly value: string;
  readonly revealed: boolean;
  readonly disabled: boolean;
  readonly webT: WebTranslate;
  readonly onChange: (value: string) => void;
  readonly onToggleReveal: () => void;
}

function CredentialField(p: CredentialFieldProps) {
  const canReveal = p.value.length > 0;
  return (
    <div style={colGap(6)}>
      <div style={rowBetween}>
        <label htmlFor={p.id} style={text(13, INK, 500)}>{p.label}</label>
        {p.stored ? <span data-credential-stored={p.fieldKey} style={pillStyle("neutral")}>{p.webT("settings.slack.credentials.stored")}</span> : null}
      </div>
      <div style={text(12, MUTED)}>{p.description}</div>
      <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
        <input
          id={p.id} type={canReveal && p.revealed ? "text" : "password"} autoComplete="off" spellCheck={false}
          disabled={p.disabled} value={p.value}
          placeholder={p.stored ? p.webT("settings.slack.credentials.storedPlaceholder") : p.placeholder}
          onChange={(e) => p.onChange(e.target.value)}
          style={{ ...inputStyle(p.disabled), flex: "1 1 0%", fontFamily: canReveal ? MONO : FONT }}
        />
        {canReveal ? (
          <Button
            onClick={p.onToggleReveal} disabled={p.disabled}
            label={p.webT(p.revealed ? "settings.slack.credentials.hideAria" : "settings.slack.credentials.showAria", { label: p.label })}
          >
            {p.webT(p.revealed ? "settings.slack.credentials.hide" : "settings.slack.credentials.show")}
          </Button>
        ) : null}
      </div>
    </div>
  );
}

interface AccountLinkingPanelProps {
  readonly authMode: SlackAuthMode;
  readonly hasConnection: boolean;
  readonly busy: boolean;
  readonly linkedUsers: ReadonlyArray<SlackLinkedUser>;
  readonly linkCode: SlackLinkCodeResult | null;
  readonly generatingLinkCode: boolean;
  readonly linkCodeError: string | null;
  readonly unlinkingUserId: string | null;
  readonly unlinkError: string | null;
  readonly canGenerateLinkCode: boolean;
  readonly canUnlinkUser: boolean;
  readonly webT: WebTranslate;
  readonly onGenerateLinkCode: () => void;
  readonly onUnlinkUser: (slackUserId: string) => void;
}

function AccountLinkingPanel(p: AccountLinkingPanelProps) {
  const linkingBusy = p.generatingLinkCode || p.unlinkingUserId !== null;
  const generateDisabled = !p.hasConnection || p.busy || linkingBusy || !p.canGenerateLinkCode;
  return (
    <div data-slack-account-linking="" style={{ ...cardStyle, marginTop: 4, borderColor: p.authMode === "linked" ? BORDER_STRONG : BORDER }}>
      <div style={rowBetween}>
        <div style={colGap(2)}>
          <div style={rowCenter}>
            <span style={text(13, INK, 600)}>{p.webT("settings.slack.linking.title")}</span>
            <span data-slack-linked-count="" style={{ ...pillStyle("subtle"), fontVariantNumeric: "tabular-nums" }}>
              {p.webT("settings.slack.linking.count", { count: p.linkedUsers.length })}
            </span>
          </div>
          <div style={text(12, MUTED)}>
            {p.authMode === "linked" ? p.webT("settings.slack.linking.descriptionLinked") : p.webT("settings.slack.linking.descriptionWorkspace")}
          </div>
        </div>
        <Button onClick={p.onGenerateLinkCode} disabled={generateDisabled} label={p.webT("settings.slack.linking.generateAria")}>
          {p.generatingLinkCode ? p.webT("settings.slack.linking.generating") : p.webT("settings.slack.linking.generateAction")}
        </Button>
      </div>

      {p.linkCode ? (
        <div role="status" data-slack-link-code="" style={{ ...boxStyle(BORDER_STRONG), ...colGap(6) }}>
          <div style={rowBetween}>
            <span style={text(12, INK, 500)}>{p.webT("settings.slack.linking.codeTitle")}</span>
            <span style={{ ...text(12, MUTED), fontVariantNumeric: "tabular-nums" }}>
              {p.webT("settings.slack.linking.expiresAt", { expiresAt: p.linkCode.expiresAt })}
            </span>
          </div>
          <div style={rowCenter}>
            <code data-slack-link-code-value="" style={{ ...codeChipStyle, fontSize: 14, fontWeight: 600, letterSpacing: "0.04em", padding: "4px 8px" }}>
              {p.linkCode.code}
            </code>
            <span style={text(12, MUTED)}>
              {p.webT("settings.slack.linking.dmPrefix")} <code data-slack-link-dm-command="" style={codeChipStyle}>{`link ${p.linkCode.code}`}</code>
            </span>
          </div>
        </div>
      ) : null}

      {p.linkCodeError ? (
        <div role="alert" data-slack-link-code-error="" style={{ ...rowBetween, ...boxStyle(DANGER_BORDER) }}>
          <span style={text(12, DANGER)}>{p.linkCodeError}</span>
          <Button onClick={p.onGenerateLinkCode} disabled={generateDisabled} label={p.webT("settings.slack.linking.retryAria")}>
            {p.webT("settings.slack.retry")}
          </Button>
        </div>
      ) : null}

      <ErrorLine error={p.unlinkError} />

      {p.linkedUsers.length > 0 ? (
        <div role="list" aria-label={p.webT("settings.slack.linking.listAria")} data-slack-linked-users="" style={{ border: `1px solid ${BORDER}`, borderRadius: 8, backgroundColor: SURFACE, overflow: "hidden" }}>
          {p.linkedUsers.map((user, index) => (
            <div key={user.slackUserId} role="listitem" data-linked-slack-user={user.slackUserId} style={{ ...rowBetween, padding: "8px 12px", borderBottom: index < p.linkedUsers.length - 1 ? `1px solid ${LINE}` : undefined }}>
              <div style={{ ...colGap(2), minWidth: 0 }}>
                <div style={rowCenter}>
                  {user.displayName ? <span style={text(13, INK, 500)}>{user.displayName}</span> : null}
                  <span style={{ ...text(12, user.displayName ? MUTED : INK, 500), fontFamily: MONO }}>{user.slackUserId}</span>
                </div>
                <div style={text(12, MUTED)}>
                  {p.webT("settings.slack.linking.goatAccount")} <span style={{ fontFamily: MONO, color: INK }}>{user.goatAccountId}</span>
                  {user.linkedAt ? ` · ${p.webT("settings.slack.linking.linkedAt", { date: user.linkedAt })}` : ""}
                </div>
              </div>
              {p.canUnlinkUser ? (
                <Button danger onClick={() => p.onUnlinkUser(user.slackUserId)} disabled={!p.hasConnection || p.busy || linkingBusy} label={p.webT("settings.slack.linking.unlinkAria", { slackUserId: user.slackUserId })}>
                  {p.unlinkingUserId === user.slackUserId ? p.webT("settings.slack.linking.unlinking") : p.webT("settings.slack.linking.unlinkAction")}
                </Button>
              ) : null}
            </div>
          ))}
        </div>
      ) : (
        <div data-slack-linked-empty="" style={text(12, FAINT)}>
          {p.webT("settings.slack.linking.emptyPrefix")} <code style={codeChipStyle}>{"link <CODE>"}</code>{p.webT("settings.slack.linking.emptySuffix")}
        </div>
      )}
    </div>
  );
}

export function SlackSettingsPage({
  config, loading = false, loadError = null, availableBots, linkedUsers, headerLead,
  onSave, onTestPing, onReconnect, onDisconnect, onGenerateLinkCode, onUnlinkUser, onRetryLoad,
}: SlackSettingsPageProps): ReactNode {
  const webT = useWebT();
  const idPrefix = useId();
  const currentConnectionId = config?.connectionId ?? null;
  const currentSettingsKey = settingsKeyFromConfig(config);

  const [rawSession, setRawSession] = useState<SlackFormSessionState>(() => createEmptySlackSession(currentConnectionId));
  const [saving, setSaving] = useState<boolean>(false);
  const [actionBusy, setActionBusy] = useState<"ping" | "reconnect" | "disconnect" | null>(null);
  const [generatingLinkCode, setGeneratingLinkCode] = useState<boolean>(false);
  const [unlinkingUserId, setUnlinkingUserId] = useState<string | null>(null);

  const authModeRefs = useRef<Array<HTMLButtonElement | null>>([]);
  const scopeRefs = useRef<Array<HTMLButtonElement | null>>([]);

  // Pure connection-scoped derivation: zero render-phase setState, zero useEffect, preserves DOM nodes.
  const preservedStatus = rawSession.connectionId === null && currentConnectionId !== null ? rawSession.saveStatus : null;
  const session: SlackFormSessionState =
    rawSession.connectionId === currentConnectionId ? rawSession : createEmptySlackSession(currentConnectionId, preservedStatus);

  const configBaseline = baselineFromConfig(config);
  const savedBaseline =
    session.baselineOverride !== null && session.baselineOverrideConfigKey === currentSettingsKey
      ? session.baselineOverride
      : configBaseline;
  const draft = session.draft ?? savedBaseline;
  const signingSecretOpen = session.signingSecretToggled ?? (config?.hasSigningSecret === true);
  const bindingsOpen = session.bindingsToggled ?? ((config?.botBindings.length ?? 0) > 0);
  const bindingBotInput = session.bindingBotInput ?? (availableBots?.[0]?.id ?? "");

  const updateSession = (updater: (current: SlackFormSessionState) => SlackFormSessionState) => {
    setRawSession((prev) => {
      const normalized =
        prev.connectionId === currentConnectionId
          ? prev
          : createEmptySlackSession(currentConnectionId, prev.connectionId === null && currentConnectionId !== null ? prev.saveStatus : null);
      return updater(normalized);
    });
  };

  const liveStatus = liveStatusFromConfig(config);
  const isDirty = !sameEditableSettings(draft, savedBaseline) || hasTypedCredentials(session.creds);
  const hasStoredCredentials = config !== null && (config.hasAppToken || config.hasBotToken || config.hasSigningSecret);
  const isUnconfigured = config === null || (!config.hasAppToken && !config.hasBotToken);
  const statusInfo = STATUS_META[liveStatus.status];
  const connectionError = formatSlackConnectionError(liveStatus.lastError, webT);
  const deliveryError = formatSlackDeliveryError(liveStatus.lastDeliveryError, webT);
  const busy = saving || actionBusy !== null;

  const updateDraft = (patch: Partial<EditableSettings>) => {
    updateSession((current) => {
      const nextDraft: EditableSettings = { ...(current.draft ?? savedBaseline), ...patch };
      return { ...current, draft: sameEditableSettings(nextDraft, savedBaseline) ? null : nextDraft, saveError: null, saveStatus: null };
    });
  };

  const updateCred = (key: keyof TypedCredentials, value: string) => {
    updateSession((current) => ({
      ...current,
      creds: { ...current.creds, [key]: value },
      revealed: value.length === 0 && current.revealed[key] ? { ...current.revealed, [key]: false } : current.revealed,
      saveError: null,
      saveStatus: null,
    }));
  };

  const addAllowedChannels = () => {
    const merged = mergeAllowedChannelIds(draft.allowedChannelIds, session.channelInput, webT);
    if (!merged.ok) return updateSession((cur) => ({ ...cur, channelInputError: merged.error }));
    updateSession((cur) => {
      const nextDraft: EditableSettings = { ...(cur.draft ?? savedBaseline), allowedChannelIds: merged.next };
      return { ...cur, draft: sameEditableSettings(nextDraft, savedBaseline) ? null : nextDraft, channelInput: "", channelInputError: null, saveError: null, saveStatus: null };
    });
  };

  const addBotBinding = () => {
    const added = appendBotBinding(draft.botBindings, session.bindingChannelInput, bindingBotInput, availableBots, webT);
    if (!added.ok) return updateSession((cur) => ({ ...cur, bindingError: added.error }));
    updateSession((cur) => {
      const nextDraft: EditableSettings = { ...(cur.draft ?? savedBaseline), botBindings: added.next };
      return { ...cur, draft: sameEditableSettings(nextDraft, savedBaseline) ? null : nextDraft, bindingChannelInput: "", bindingError: null, saveError: null, saveStatus: null };
    });
  };

  const persistSettings = async (
    payloadSettings: EditableSettings,
    credentialsPatch: SlackCredentialsDraft | undefined,
    successText: string,
    failureFallback: string,
    syncDraft: boolean,
  ) => {
    if (!onSave) return updateSession((cur) => ({ ...cur, saveError: webT("settings.slack.save.disconnectedError") }));
    updateSession((cur) => ({ ...cur, saveError: null, saveStatus: null }));
    setSaving(true);
    try {
      await onSave({
        ...(config ? { connectionId: config.connectionId } : {}),
        enabled: payloadSettings.enabled,
        authMode: payloadSettings.authMode,
        unlinkedRuntimeModeCeiling: payloadSettings.unlinkedRuntimeModeCeiling,
        channelScope: payloadSettings.channelScope,
        allowedChannelIds: [...payloadSettings.allowedChannelIds],
        botBindings: payloadSettings.botBindings.map((item) => ({ ...item })),
        ...(credentialsPatch ? { credentials: credentialsPatch } : {}),
      });
      updateSession((cur) => {
        const nextDraft = syncDraft ? null : cur.draft ? { ...cur.draft, enabled: payloadSettings.enabled } : null;
        return {
          ...cur,
          baselineOverride: payloadSettings,
          baselineOverrideConfigKey: currentSettingsKey,
          draft: nextDraft && !sameEditableSettings(nextDraft, payloadSettings) ? nextDraft : null,
          creds: EMPTY_CREDS,
          revealed: EMPTY_REVEALED,
          confirmClear: false,
          saveError: null,
          saveStatus: successText,
        };
      });
    } catch (error) {
      updateSession((cur) => ({ ...cur, saveError: errorMessageOf(error, failureFallback) }));
    } finally {
      setSaving(false);
    }
  };

  const handleSave = async () => {
    const validationError = validateSlackSettingsDraft(draft, session.creds, config, webT);
    if (validationError) return updateSession((cur) => ({ ...cur, saveStatus: null, saveError: validationError }));
    await persistSettings(draft, buildCredentialsPatch(session.creds), webT("settings.slack.save.savedStatus"), webT("settings.slack.save.saveError"), true);
  };

  const handleConfirmClearCredentials = async () => {
    if (!config) return;
    await persistSettings({ ...savedBaseline, enabled: false }, { clearCredentials: true }, webT("settings.slack.save.clearedStatus"), webT("settings.slack.save.clearError"), false);
  };

  const handleReset = () => {
    updateSession((cur) => ({
      ...cur, draft: null, creds: EMPTY_CREDS, revealed: EMPTY_REVEALED, channelInput: "", channelInputError: null,
      bindingChannelInput: "", bindingError: null, confirmClear: false, saveError: null, saveStatus: null,
    }));
  };

  const handleGenerateLinkCode = async () => {
    if (!config || !onGenerateLinkCode) return;
    setGeneratingLinkCode(true);
    updateSession((cur) => ({ ...cur, linkCodeError: null }));
    try {
      const code = await onGenerateLinkCode(config.connectionId);
      updateSession((cur) => ({ ...cur, linkCode: code, linkCodeError: null }));
    } catch (error) {
      updateSession((cur) => ({ ...cur, linkCode: null, linkCodeError: errorMessageOf(error, webT("settings.slack.linking.generateError")) }));
    } finally {
      setGeneratingLinkCode(false);
    }
  };

  const handleUnlinkUser = async (slackUserId: string) => {
    if (!config || !onUnlinkUser) return;
    setUnlinkingUserId(slackUserId);
    updateSession((cur) => ({ ...cur, unlinkError: null }));
    try {
      await onUnlinkUser(config.connectionId, slackUserId);
    } catch (error) {
      updateSession((cur) => ({ ...cur, unlinkError: errorMessageOf(error, webT("settings.slack.linking.unlinkError", { slackUserId })) }));
    } finally {
      setUnlinkingUserId(null);
    }
  };

  const runAction = async (kind: "ping" | "reconnect" | "disconnect") => {
    if (!config) return;
    setActionBusy(kind);
    updateSession((cur) => ({ ...cur, actionFeedback: null }));
    try {
      if (kind === "ping" && onTestPing) {
        const feedback = formatSlackPingFeedback(await onTestPing(config.connectionId), webT);
        updateSession((cur) => ({ ...cur, actionFeedback: feedback }));
      } else if (kind === "reconnect" && onReconnect) {
        await onReconnect(config.connectionId);
        updateSession((cur) => ({ ...cur, actionFeedback: { tone: "neutral", text: webT("settings.slack.action.reconnectFeedback") } }));
      } else if (kind === "disconnect" && onDisconnect) {
        await onDisconnect(config.connectionId);
        updateSession((cur) => ({ ...cur, actionFeedback: { tone: "neutral", text: webT("settings.slack.action.disconnectFeedback") } }));
      }
    } catch (error) {
      const fallback = kind === "ping" ? webT("settings.slack.action.pingFallbackError")
        : kind === "reconnect" ? webT("settings.slack.action.reconnectFallbackError") : webT("settings.slack.action.disconnectFallbackError");
      updateSession((cur) => ({ ...cur, actionFeedback: { tone: "error", text: errorMessageOf(error, fallback) } }));
    } finally {
      setActionBusy(null);
    }
  };

  const botNameById = (botId: string): string => {
    const match = availableBots?.find((bot) => bot.id === botId);
    return match ? `${match.name} (${match.id})` : botId;
  };

  const submitOnEnter = (fn: () => void) => (event: KeyboardEvent<HTMLInputElement>) => {
    if (event.key === "Enter") { event.preventDefault(); fn(); }
  };

  const customCeilingOption = !isKnownRuntimeMode(draft.unlinkedRuntimeModeCeiling) ? draft.unlinkedRuntimeModeCeiling : null;

  return (
    <div data-settings-page="slack" style={{ backgroundColor: "var(--goat2-canvas, #FFFFFF)", display: "flex", flex: "1 1 0%", justifyContent: "center", minWidth: 0, overflow: "auto" }}>
      <style>{SCOPED_STYLES}</style>
      <div style={{ boxSizing: "border-box", width: "100%", maxWidth: 720, padding: "28px 32px 48px", ...colGap(0) }}>
        {headerLead ? <div style={{ marginBottom: 12 }}>{headerLead}</div> : null}

        <header style={{ ...colGap(4), marginBottom: 18 }}>
          <h1 style={{ ...text(20, INK, 600), margin: 0, textWrap: "balance" }}>{webT("settings.slack.title")}</h1>
          <p style={{ ...text(13, MUTED), margin: 0, maxWidth: "65ch" }}>{webT("settings.slack.subtitle")}</p>
        </header>

        {loading && config === null ? (
          <SlackLoadingSkeleton webT={webT} />
        ) : loadError && config === null ? (
          <section role="alert" aria-label={webT("settings.slack.loadErrorAria")} data-slack-load-error="" style={{ ...cardStyle, borderColor: DANGER_BORDER, backgroundColor: SURFACE }}>
            <div style={text(14, INK, 600)}>{webT("settings.slack.loadErrorTitle")}</div>
            <p style={{ ...text(13, MUTED), margin: 0 }}>{loadError}</p>
            {onRetryLoad ? <div><Button onClick={onRetryLoad} label={webT("settings.slack.retryLoadAria")}>{webT("settings.slack.retry")}</Button></div> : null}
          </section>
        ) : (
          <>
            {isUnconfigured ? (
              <section aria-label={webT("settings.slack.onboardingAria")} data-slack-empty-onboarding="" style={{ ...cardStyle, marginBottom: 14 }}>
                <div style={text(14, INK, 600)}>{webT("settings.slack.onboardingTitle")}</div>
                <p style={{ ...text(13, MUTED), margin: 0, maxWidth: "65ch" }}>{webT("settings.slack.onboardingBody")}</p>
              </section>
            ) : null}

            <Section title={webT("settings.slack.section.connectionStatus")}>
              <div style={cardStyle} data-slack-status-card="">
                <div style={rowBetween}>
                  <div style={{ ...rowCenter, minWidth: 0 }}>
                    <DotMark dot={statusInfo.dot} />
                    <span data-slack-status-label="" style={text(14, INK, 600)}>{webT(statusInfo.labelKey)}</span>
                    {liveStatus.teamId ? <span data-slack-team-id="" style={pillStyle("subtle")}>{webT("settings.slack.workspaceTag", { teamId: liveStatus.teamId })}</span> : null}
                    {liveStatus.botUserId ? <span data-slack-bot-user-id="" style={pillStyle("subtle")}>{webT("settings.slack.botTag", { botUserId: liveStatus.botUserId })}</span> : null}
                  </div>
                  <div style={rowCenter}>
                    <span style={text(12, MUTED)}>{draft.enabled ? webT("settings.slack.toggleEnabled") : webT("settings.slack.toggleDisabled")}</span>
                    <Toggle on={draft.enabled} onChange={(next) => updateDraft({ enabled: next })} disabled={busy} label={webT("settings.slack.toggleAria")} />
                  </div>
                </div>

                {liveStatus.lease ? (
                  <div data-slack-lease-info="" style={{ ...rowBetween, ...boxStyle(BORDER) }}>
                    <div style={{ ...colGap(2), minWidth: 0 }}>
                      <div style={text(12, INK, 500)}>{liveStatus.lease.active ? webT("settings.slack.hostOwnershipActive") : webT("settings.slack.hostOwnershipStandby")}</div>
                      <div style={{ ...text(12, MUTED), fontVariantNumeric: "tabular-nums" }}>
                        {webT("settings.slack.hostOwnershipLine", { holder: liveStatus.lease.holderMachineId ?? webT("settings.slack.hostOwnershipUnassigned") })}
                      </div>
                    </div>
                    <span style={pillStyle("neutral")}>{liveStatus.lease.active ? webT("settings.slack.hostOwnershipActivePill") : webT("settings.slack.hostOwnershipStandbyPill")}</span>
                  </div>
                ) : null}

                {connectionError ? (
                  <div role="alert" data-slack-connection-error="" style={{ ...rowBetween, ...boxStyle(DANGER_BORDER) }}>
                    <span style={text(12, DANGER)}>{connectionError}</span>
                    {config && onReconnect ? (
                      <Button onClick={() => void runAction("reconnect")} disabled={busy} label={webT("settings.slack.action.reconnectAfterErrorAria")}>{webT("settings.slack.action.reconnect")}</Button>
                    ) : null}
                  </div>
                ) : null}

                {deliveryError ? (
                  <div role="alert" data-slack-delivery-error="" style={{ ...boxStyle(BORDER_STRONG), ...text(12, WARN) }}>{deliveryError}</div>
                ) : null}

                {config ? (
                  <div style={rowCenter}>
                    <Button onClick={() => void runAction("ping")} disabled={busy || !onTestPing} label={webT("settings.slack.action.testPingAria")}>
                      {actionBusy === "ping" ? webT("settings.slack.action.testing") : webT("settings.slack.action.testPing")}
                    </Button>
                    <Button onClick={() => void runAction("reconnect")} disabled={busy || !onReconnect} label={webT("settings.slack.action.reconnectAria")}>
                      {actionBusy === "reconnect" ? webT("settings.slack.action.reconnecting") : webT("settings.slack.action.reconnect")}
                    </Button>
                    <Button onClick={() => void runAction("disconnect")} disabled={busy || !onDisconnect || (!config.enabled && liveStatus.status === "disabled")} label={webT("settings.slack.action.disconnectAria")}>
                      {actionBusy === "disconnect" ? webT("settings.slack.action.disconnecting") : webT("settings.slack.action.disconnect")}
                    </Button>
                  </div>
                ) : null}

                {session.actionFeedback ? (
                  <div role={session.actionFeedback.tone === "error" ? "alert" : "status"} data-slack-action-feedback="" style={text(12, session.actionFeedback.tone === "error" ? DANGER : MUTED)}>
                    {session.actionFeedback.text}
                  </div>
                ) : null}
              </div>
            </Section>

            <Section title={webT("settings.slack.section.identityPolicy")}>
              <div role="radiogroup" aria-label={webT("settings.slack.section.identityPolicy")} style={colGap(8)}>
                {AUTH_MODE_OPTIONS.map((option, index) => {
                  const selected = draft.authMode === option.value;
                  return (
                    <button
                      key={option.value} ref={(el) => { authModeRefs.current[index] = el; }}
                      type="button" role="radio" aria-checked={selected} tabIndex={selected ? 0 : -1} disabled={busy}
                      data-auth-mode={option.value} onClick={() => updateDraft({ authMode: option.value })}
                      onKeyDown={(e) => handleRovingRadioKeyDown(e, AUTH_MODE_OPTIONS, index, busy, authModeRefs.current, (value) => updateDraft({ authMode: value }))}
                      style={{
                        boxSizing: "border-box", textAlign: "left", display: "flex", alignItems: "flex-start", gap: 10,
                        padding: "12px 14px", borderRadius: 10, border: `1px solid ${selected ? INK : BORDER}`,
                        backgroundColor: selected ? SURFACE_MUTED : SURFACE, cursor: busy ? "default" : "pointer",
                      }}
                    >
                      <span aria-hidden="true" style={{ marginTop: 3, width: 14, height: 14, borderRadius: 99, border: `1.5px solid ${selected ? INK : BORDER_STRONG}`, display: "inline-flex", alignItems: "center", justifyContent: "center", flexShrink: 0 }}>
                        {selected ? <span style={{ width: 6, height: 6, borderRadius: 99, backgroundColor: INK }} /> : null}
                      </span>
                      <span style={colGap(2)}>
                        <span style={text(13, INK, selected ? 600 : 500)}>{webT(option.headingKey)}</span>
                        <span style={text(12, MUTED)}>{webT(option.descriptionKey)}</span>
                      </span>
                    </button>
                  );
                })}
              </div>

              {draft.authMode === "workspace" ? (
                <div data-unlinked-ceiling-panel="" style={{ ...cardStyle, marginTop: 4 }}>
                  <div style={colGap(6)}>
                    <label htmlFor={`${idPrefix}-unlinked-ceiling`} style={text(13, INK, 500)}>{webT("settings.slack.unlinkedLimit.label")}</label>
                    <div style={text(12, MUTED)}>{webT("settings.slack.unlinkedLimit.description")}</div>
                    <select
                      id={`${idPrefix}-unlinked-ceiling`} aria-label={webT("settings.slack.unlinkedLimit.label")} disabled={busy}
                      value={draft.unlinkedRuntimeModeCeiling} onChange={(e) => updateDraft({ unlinkedRuntimeModeCeiling: e.target.value })}
                      style={{ ...inputStyle(busy), cursor: busy ? "default" : "pointer" }}
                    >
                      {UNLINKED_MODE_OPTIONS.map((opt) => <option key={opt.value} value={opt.value}>{webT(opt.labelKey)}</option>)}
                      {customCeilingOption ? <option value={customCeilingOption}>{customCeilingOption}</option> : null}
                    </select>
                  </div>
                  <div role="note" style={{ ...boxStyle(BORDER_STRONG), ...text(12, draft.unlinkedRuntimeModeCeiling === "full-access" ? WARN : MUTED) }}>
                    {draft.unlinkedRuntimeModeCeiling === "full-access"
                      ? webT("settings.slack.unlinkedLimit.cautionFullAccess")
                      : webT("settings.slack.unlinkedLimit.cautionStandard")}
                  </div>
                </div>
              ) : null}

              <AccountLinkingPanel
                authMode={draft.authMode} hasConnection={config !== null} busy={busy} linkedUsers={linkedUsers ?? []}
                linkCode={session.linkCode} generatingLinkCode={generatingLinkCode} linkCodeError={session.linkCodeError}
                unlinkingUserId={unlinkingUserId} unlinkError={session.unlinkError}
                canGenerateLinkCode={onGenerateLinkCode !== undefined} canUnlinkUser={onUnlinkUser !== undefined} webT={webT}
                onGenerateLinkCode={() => void handleGenerateLinkCode()} onUnlinkUser={(id) => void handleUnlinkUser(id)}
              />
            </Section>

            <Section title={webT("settings.slack.section.credentials")}>
              <div style={text(12, MUTED)}>{webT("settings.slack.credentials.note")}</div>
              <div style={cardStyle}>
                <CredentialField
                  id={`${idPrefix}-app-token`} fieldKey="appToken" label={webT("settings.slack.credentials.appTokenLabel")}
                  description={webT("settings.slack.credentials.appTokenDescription")} stored={config?.hasAppToken === true}
                  placeholder="xapp-..." value={session.creds.appToken} revealed={session.revealed.appToken} disabled={busy} webT={webT}
                  onChange={(v) => updateCred("appToken", v)} onToggleReveal={() => updateSession((c) => ({ ...c, revealed: { ...c.revealed, appToken: !c.revealed.appToken } }))}
                />
                <CredentialField
                  id={`${idPrefix}-bot-token`} fieldKey="botToken" label={webT("settings.slack.credentials.botTokenLabel")}
                  description={webT("settings.slack.credentials.botTokenDescription")} stored={config?.hasBotToken === true}
                  placeholder="xoxb-..." value={session.creds.botToken} revealed={session.revealed.botToken} disabled={busy} webT={webT}
                  onChange={(v) => updateCred("botToken", v)} onToggleReveal={() => updateSession((c) => ({ ...c, revealed: { ...c.revealed, botToken: !c.revealed.botToken } }))}
                />
                <div style={{ borderTop: `1px solid ${LINE}`, paddingTop: 10, ...colGap(10) }}>
                  <div style={rowBetween}>
                    <button type="button" aria-expanded={signingSecretOpen} onClick={() => updateSession((c) => ({ ...c, signingSecretToggled: !signingSecretOpen }))} style={disclosureBtnStyle}>
                      <Chevron open={signingSecretOpen} />
                      <span>{webT("settings.slack.credentials.signingSecretOptional")}</span>
                    </button>
                    {config?.hasSigningSecret ? (
                      <span data-credential-stored="signingSecret" style={pillStyle("neutral")}>{webT("settings.slack.credentials.stored")}</span>
                    ) : (
                      <span style={text(12, MUTED)}>{webT("settings.slack.credentials.signingSecretHint")}</span>
                    )}
                  </div>
                  {signingSecretOpen ? (
                    <CredentialField
                      id={`${idPrefix}-signing-secret`} fieldKey="signingSecret" label={webT("settings.slack.credentials.signingSecretLabel")}
                      description={webT("settings.slack.credentials.signingSecretDescription")} stored={config?.hasSigningSecret === true}
                      placeholder={webT("settings.slack.credentials.signingSecretPlaceholder")} value={session.creds.signingSecret}
                      revealed={session.revealed.signingSecret} disabled={busy} webT={webT}
                      onChange={(v) => updateCred("signingSecret", v)} onToggleReveal={() => updateSession((c) => ({ ...c, revealed: { ...c.revealed, signingSecret: !c.revealed.signingSecret } }))}
                    />
                  ) : null}
                </div>

                {hasStoredCredentials ? (
                  <div style={{ borderTop: `1px solid ${LINE}`, paddingTop: 12, ...colGap(8) }}>
                    {session.confirmClear ? (
                      <div data-clear-credentials-confirm="" style={{ ...rowBetween, ...boxStyle(DANGER_BORDER) }}>
                        <span style={text(12, INK)}>{webT("settings.slack.credentials.clearConfirmText")}</span>
                        <div style={rowCenter}>
                          <Button onClick={() => updateSession((c) => ({ ...c, confirmClear: false }))} disabled={busy} label={webT("settings.slack.credentials.clearCancelAria")}>
                            {webT("settings.slack.credentials.clearCancel")}
                          </Button>
                          <Button danger onClick={() => void handleConfirmClearCredentials()} disabled={busy} label={webT("settings.slack.credentials.clearConfirmAria")}>
                            {webT("settings.slack.credentials.clearConfirmAction")}
                          </Button>
                        </div>
                      </div>
                    ) : (
                      <div style={rowBetween}>
                        <span style={text(12, MUTED)}>{webT("settings.slack.credentials.clearPrompt")}</span>
                        <Button danger onClick={() => updateSession((c) => ({ ...c, confirmClear: true }))} disabled={busy} label={webT("settings.slack.credentials.clearAction")}>
                          {webT("settings.slack.credentials.clearAction")}
                        </Button>
                      </div>
                    )}
                  </div>
                ) : null}
              </div>
            </Section>

            <Section title={webT("settings.slack.section.channelScope")}>
              <div style={cardStyle}>
                <div style={colGap(8)}>
                  <div style={text(13, INK, 500)}>{webT("settings.slack.scope.label")}</div>
                  <div style={text(12, MUTED)}>{webT("settings.slack.scope.description")}</div>
                  <div role="radiogroup" aria-label={webT("settings.slack.scope.groupAria")} style={rowCenter}>
                    {SCOPE_OPTIONS.map((option, index) => {
                      const selected = draft.channelScope === option.value;
                      return (
                        <button
                          key={option.value} ref={(el) => { scopeRefs.current[index] = el; }}
                          type="button" role="radio" aria-checked={selected} tabIndex={selected ? 0 : -1} disabled={busy}
                          data-channel-scope={option.value} onClick={() => updateDraft({ channelScope: option.value })}
                          onKeyDown={(e) => handleRovingRadioKeyDown(e, SCOPE_OPTIONS, index, busy, scopeRefs.current, (value) => updateDraft({ channelScope: value }))}
                          style={{
                            boxSizing: "border-box", padding: "7px 12px", borderRadius: 8,
                            border: `1px solid ${selected ? INK : BORDER_STRONG}`, backgroundColor: selected ? SURFACE_MUTED : SURFACE,
                            cursor: busy ? "default" : "pointer", ...text(13, INK, selected ? 600 : 500),
                          }}
                        >
                          {webT(option.labelKey)}
                        </button>
                      );
                    })}
                  </div>
                </div>

                {draft.channelScope === "listed" ? (
                  <div data-channel-allowlist="" style={{ borderTop: `1px solid ${LINE}`, paddingTop: 12, ...colGap(10) }}>
                    <label htmlFor={`${idPrefix}-allow-channel`} style={text(13, INK, 500)}>{webT("settings.slack.allowlist.label")}</label>
                    <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                      <input
                        id={`${idPrefix}-allow-channel`} type="text" aria-label={webT("settings.slack.allowlist.inputAria")}
                        placeholder="C0123456789" disabled={busy} value={session.channelInput}
                        onChange={(e) => updateSession((c) => ({ ...c, channelInputError: null, channelInput: e.target.value }))}
                        onKeyDown={submitOnEnter(addAllowedChannels)}
                        style={{ ...inputStyle(busy), flex: "1 1 0%", fontFamily: MONO }}
                      />
                      <Button onClick={addAllowedChannels} disabled={busy} label={webT("settings.slack.allowlist.addAria")}>{webT("settings.slack.allowlist.addAction")}</Button>
                    </div>
                    <ErrorLine error={session.channelInputError} />
                    {draft.allowedChannelIds.length > 0 ? (
                      <ul aria-label={webT("settings.slack.allowlist.listAria")} style={{ listStyle: "none", margin: 0, padding: 0, display: "flex", flexWrap: "wrap", gap: 6 }}>
                        {draft.allowedChannelIds.map((channelId) => (
                          <li key={channelId} style={{ display: "inline-flex", alignItems: "center", gap: 6, padding: "3px 8px", borderRadius: 6, border: `1px solid ${BORDER_STRONG}`, backgroundColor: SURFACE }}>
                            <span style={{ ...text(12, INK, 500), fontFamily: MONO }}>{channelId}</span>
                            <button
                              type="button" disabled={busy} aria-label={webT("settings.slack.allowlist.removeAria", { channelId })}
                              onClick={() => updateDraft({ allowedChannelIds: draft.allowedChannelIds.filter((c) => c !== channelId) })}
                              style={{ all: "unset", cursor: busy ? "default" : "pointer", borderRadius: 4, ...text(12, MUTED, 600), paddingInline: 2 }}
                            >
                              ×
                            </button>
                          </li>
                        ))}
                      </ul>
                    ) : (
                      <div style={text(12, FAINT)}>{webT("settings.slack.allowlist.empty")}</div>
                    )}
                  </div>
                ) : null}

                <div style={{ borderTop: `1px solid ${LINE}`, paddingTop: 12, ...colGap(10) }}>
                  <div style={rowBetween}>
                    <button type="button" aria-expanded={bindingsOpen} onClick={() => updateSession((c) => ({ ...c, bindingsToggled: !bindingsOpen }))} style={disclosureBtnStyle}>
                      <Chevron open={bindingsOpen} />
                      <span>{webT("settings.slack.bindings.title")}</span>
                    </button>
                    <span data-binding-count="" style={{ ...pillStyle("subtle"), fontVariantNumeric: "tabular-nums" }}>
                      {draft.botBindings.length} / {SLACK_BOT_BINDING_LIMIT}
                    </span>
                  </div>
                  {!bindingsOpen ? (
                    <div style={text(12, MUTED)}>{webT("settings.slack.bindings.collapsedNote")}</div>
                  ) : (
                    <div data-bot-bindings-panel="" style={colGap(10)}>
                      <div style={text(12, MUTED)}>{webT("settings.slack.bindings.description")}</div>
                      <div style={rowCenter}>
                        <input
                          type="text" aria-label={webT("settings.slack.bindings.channelInputAria")} placeholder="C0123456789"
                          disabled={busy || draft.botBindings.length >= SLACK_BOT_BINDING_LIMIT} value={session.bindingChannelInput}
                          onChange={(e) => updateSession((c) => ({ ...c, bindingError: null, bindingChannelInput: e.target.value }))}
                          onKeyDown={submitOnEnter(addBotBinding)}
                          style={{ ...inputStyle(busy), flex: "1 1 160px", fontFamily: MONO }}
                        />
                        {availableBots && availableBots.length > 0 ? (
                          <select
                            aria-label={webT("settings.slack.bindings.botSelectAria")}
                            disabled={busy || draft.botBindings.length >= SLACK_BOT_BINDING_LIMIT}
                            value={bindingBotInput || availableBots[0]?.id || ""}
                            onChange={(e) => updateSession((c) => ({ ...c, bindingError: null, bindingBotInput: e.target.value }))}
                            style={{ ...inputStyle(busy), cursor: busy ? "default" : "pointer", flex: "1 1 180px" }}
                          >
                            {availableBots.map((bot) => <option key={bot.id} value={bot.id}>{bot.name}</option>)}
                          </select>
                        ) : (
                          <input
                            type="text" aria-label={webT("settings.slack.bindings.botInputAria")} placeholder={webT("settings.slack.bindings.botInputPlaceholder")}
                            disabled={busy || draft.botBindings.length >= SLACK_BOT_BINDING_LIMIT} value={bindingBotInput}
                            onChange={(e) => updateSession((c) => ({ ...c, bindingError: null, bindingBotInput: e.target.value }))}
                            onKeyDown={submitOnEnter(addBotBinding)}
                            style={{ ...inputStyle(busy), flex: "1 1 180px", fontFamily: MONO }}
                          />
                        )}
                        <Button onClick={addBotBinding} disabled={busy || draft.botBindings.length >= SLACK_BOT_BINDING_LIMIT} label={webT("settings.slack.bindings.addAria")}>
                          {webT("settings.slack.bindings.addAction")}
                        </Button>
                      </div>
                      <ErrorLine error={session.bindingError} />
                      {draft.botBindings.length > 0 ? (
                        <div role="list" aria-label={webT("settings.slack.bindings.listAria")} style={{ border: `1px solid ${BORDER}`, borderRadius: 8, backgroundColor: SURFACE, overflow: "hidden" }}>
                          {draft.botBindings.map((binding, index) => (
                            <div key={binding.channelId} role="listitem" style={{ ...rowBetween, padding: "8px 12px", borderBottom: index < draft.botBindings.length - 1 ? `1px solid ${LINE}` : undefined }}>
                              <div style={{ ...rowCenter, minWidth: 0 }}>
                                <span style={{ ...text(12, INK, 500), fontFamily: MONO }}>{binding.channelId}</span>
                                <span style={text(12, FAINT)}>→</span>
                                <span style={text(12, MUTED)}>{botNameById(binding.botId)}</span>
                              </div>
                              <Button
                                onClick={() => updateSession((c) => {
                                  const nextDraft: EditableSettings = { ...(c.draft ?? savedBaseline), botBindings: (c.draft ?? savedBaseline).botBindings.filter((b) => b.channelId !== binding.channelId) };
                                  return { ...c, draft: sameEditableSettings(nextDraft, savedBaseline) ? null : nextDraft, bindingError: null, saveError: null, saveStatus: null };
                                })}
                                disabled={busy} label={webT("settings.slack.bindings.removeAria", { channelId: binding.channelId })}
                              >
                                {webT("settings.slack.bindings.removeAction")}
                              </Button>
                            </div>
                          ))}
                        </div>
                      ) : (
                        <div style={text(12, FAINT)}>{webT("settings.slack.bindings.empty")}</div>
                      )}
                    </div>
                  )}
                </div>
              </div>
            </Section>

            <Section title={webT("settings.slack.section.save")} last>
              <div data-slack-save-bar="" style={rowBetween}>
                <div style={{ ...colGap(4), minWidth: 0 }}>
                  {session.saveError ? (
                    <ErrorLine error={session.saveError} />
                  ) : session.saveStatus ? (
                    <div role="status" data-slack-save-status="" style={text(12, MUTED)}>{session.saveStatus}</div>
                  ) : (
                    <div style={text(12, isDirty ? INK : MUTED)}>{isDirty ? webT("settings.slack.save.unsaved") : webT("settings.slack.save.allSaved")}</div>
                  )}
                </div>
                <div style={rowCenter}>
                  <Button onClick={handleReset} disabled={busy || !isDirty} label={webT("settings.slack.save.resetAria")}>{webT("settings.slack.save.reset")}</Button>
                  <Button primary onClick={() => void handleSave()} disabled={busy || (!isDirty && config !== null)} label={webT("settings.slack.save.saveAria")}>
                    {saving ? webT("settings.slack.save.saving") : webT("settings.slack.save.action")}
                  </Button>
                </div>
              </div>
            </Section>
          </>
        )}
      </div>
    </div>
  );
}

export type SlackSettingsMainProps = UseHostSlackSettingsOptions;

/**
 * Host-connected Slack settings entry for Settings › Channels › Slack.
 * Uses real Host WS RPCs when a HostProvider or adapter is present, and derives bot options from host state.
 */
export function SlackSettingsMain(props: SlackSettingsMainProps): ReactNode {
  const connectedProps = useHostSlackSettings(props);
  return <SlackSettingsPage {...connectedProps} />;
}

export default SlackSettingsMain;
