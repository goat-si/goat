import { useId, useState, type CSSProperties, type KeyboardEvent, type ReactNode } from "react";
import { Button, Chevron, DotMark, ErrorLine, FAINT, FONT, INK, LINE, MUTED, Section, Toggle, text } from "../providers/ui.tsx";
import {
  AUTH_MODE_OPTIONS, EMPTY_CREDS, EMPTY_REVEALED, SCOPE_OPTIONS, SLACK_BOT_BINDING_LIMIT, STATUS_META, UNLINKED_MODE_OPTIONS,
  appendBotBinding, baselineFromConfig, buildCredentialsPatch, errorMessageOf, formatSlackConnectionError,
  formatSlackDeliveryError, formatSlackPingFeedback, hasTypedCredentials, isKnownRuntimeMode, liveStatusFromConfig,
  mergeAllowedChannelIds, sameEditableSettings, settingsKeyFromConfig, validateSlackSettingsDraft,
  type EditableSettings, type RevealState, type SlackAuthMode, type SlackCredentialsDraft,
  type SlackLinkCodeResult, type SlackLinkedUser, type SlackSettingsPageProps, type TypedCredentials,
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
[data-settings-page="slack"] :is(button, input, select, [role="switch"], [role="radio"]):focus-visible {
  outline: 2px solid var(--goat2-focus-ring, #2F6FED) !important; outline-offset: 2px !important;
}
[data-settings-page="slack"] button:hover:not(:disabled) { filter: brightness(0.97); }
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
  display: "inline-flex", alignItems: "center", height: 20, paddingInline: 8, borderRadius: 6,
  backgroundColor: tone === "neutral" ? SURFACE_MUTED : SURFACE, border: `1px solid ${BORDER}`, ...text(11, MUTED, 500), whiteSpace: "nowrap",
});
const codeChipStyle: CSSProperties = {
  fontFamily: MONO, fontSize: 12, color: INK, backgroundColor: SURFACE_MUTED,
  border: `1px solid ${BORDER}`, borderRadius: 5, padding: "1px 6px",
};
const disclosureBtnStyle: CSSProperties = { all: "unset", display: "inline-flex", alignItems: "center", gap: 6, cursor: "pointer", ...text(13, INK, 500) };

function SkeletonBlock({ width, height }: { readonly width: string | number; readonly height: number }) {
  return <div aria-hidden="true" style={{ width, height, borderRadius: 6, backgroundColor: SURFACE_MUTED }} />;
}

function SlackLoadingSkeleton() {
  return (
    <div role="status" aria-busy="true" aria-label="Loading Slack settings" data-slack-loading="" style={colGap(16)}>
      <div style={text(13, MUTED)}>Loading Slack settings...</div>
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
  readonly onChange: (value: string) => void;
  readonly onToggleReveal: () => void;
}

function CredentialField({ id, fieldKey, label, description, stored, placeholder, value, revealed, disabled, onChange, onToggleReveal }: CredentialFieldProps) {
  const canReveal = value.length > 0;
  return (
    <div style={colGap(6)}>
      <div style={rowBetween}>
        <label htmlFor={id} style={text(13, INK, 500)}>{label}</label>
        {stored ? <span data-credential-stored={fieldKey} style={pillStyle("neutral")}>Stored</span> : null}
      </div>
      <div style={text(12, MUTED)}>{description}</div>
      <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
        <input
          id={id}
          type={canReveal && revealed ? "text" : "password"}
          autoComplete="off"
          spellCheck={false}
          disabled={disabled}
          value={value}
          placeholder={stored ? "•••••••• (stored, leave blank to keep)" : placeholder}
          onChange={(e) => onChange(e.target.value)}
          style={{ ...inputStyle(disabled), flex: "1 1 0%", fontFamily: canReveal ? MONO : FONT }}
        />
        {canReveal ? (
          <Button onClick={onToggleReveal} disabled={disabled} label={`${revealed ? "Hide" : "Show"} typed ${label}`}>
            {revealed ? "Hide" : "Show"}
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
            <span style={text(13, INK, 600)}>Linked Slack accounts</span>
            <span data-slack-linked-count="" style={{ ...pillStyle("subtle"), fontVariantNumeric: "tabular-nums" }}>{p.linkedUsers.length} linked</span>
          </div>
          <div style={text(12, MUTED)}>
            {p.authMode === "linked"
              ? "Required under linked-only policy. Generate a one-time code to link a Slack user to a GOAT account."
              : "Linked Slack users run under their own GOAT account instead of the unlinked workspace ceiling."}
          </div>
        </div>
        <Button onClick={p.onGenerateLinkCode} disabled={generateDisabled} label="Generate Slack link code">
          {p.generatingLinkCode ? "Generating..." : "Generate link code"}
        </Button>
      </div>

      {p.linkCode ? (
        <div role="status" data-slack-link-code="" style={{ ...boxStyle(BORDER_STRONG), ...colGap(6) }}>
          <div style={rowBetween}>
            <span style={text(12, INK, 500)}>One-time link code</span>
            <span style={{ ...text(11, MUTED), fontVariantNumeric: "tabular-nums" }}>Expires {p.linkCode.expiresAt}</span>
          </div>
          <div style={rowCenter}>
            <code data-slack-link-code-value="" style={{ ...codeChipStyle, fontSize: 14, fontWeight: 600, letterSpacing: "0.04em", padding: "4px 8px" }}>
              {p.linkCode.code}
            </code>
            <span style={text(12, MUTED)}>
              DM the bot <code data-slack-link-dm-command="" style={codeChipStyle}>{`link ${p.linkCode.code}`}</code>
            </span>
          </div>
        </div>
      ) : null}

      {p.linkCodeError ? (
        <div role="alert" data-slack-link-code-error="" style={{ ...rowBetween, ...boxStyle(DANGER_BORDER) }}>
          <span style={text(12, DANGER)}>{p.linkCodeError}</span>
          <Button onClick={p.onGenerateLinkCode} disabled={generateDisabled} label="Retry generating Slack link code">Retry</Button>
        </div>
      ) : null}

      <ErrorLine error={p.unlinkError} />

      {p.linkedUsers.length > 0 ? (
        <div role="list" aria-label="Linked Slack accounts" data-slack-linked-users="" style={{ border: `1px solid ${BORDER}`, borderRadius: 8, backgroundColor: SURFACE, overflow: "hidden" }}>
          {p.linkedUsers.map((user, index) => (
            <div
              key={user.slackUserId}
              role="listitem"
              data-linked-slack-user={user.slackUserId}
              style={{ ...rowBetween, padding: "8px 12px", borderBottom: index < p.linkedUsers.length - 1 ? `1px solid ${LINE}` : undefined }}
            >
              <div style={{ ...colGap(2), minWidth: 0 }}>
                <div style={rowCenter}>
                  {user.displayName ? <span style={text(13, INK, 500)}>{user.displayName}</span> : null}
                  <span style={{ ...text(12, user.displayName ? MUTED : INK, 500), fontFamily: MONO }}>{user.slackUserId}</span>
                </div>
                <div style={text(12, MUTED)}>
                  GOAT account <span style={{ fontFamily: MONO, color: INK }}>{user.goatAccountId}</span>
                  {user.linkedAt ? ` · Linked ${user.linkedAt}` : ""}
                </div>
              </div>
              {p.canUnlinkUser ? (
                <Button
                  danger
                  onClick={() => p.onUnlinkUser(user.slackUserId)}
                  disabled={!p.hasConnection || p.busy || linkingBusy}
                  label={`Unlink Slack user ${user.slackUserId}`}
                >
                  {p.unlinkingUserId === user.slackUserId ? "Unlinking..." : "Unlink"}
                </Button>
              ) : null}
            </div>
          ))}
        </div>
      ) : (
        <div data-slack-linked-empty="" style={text(12, FAINT)}>
          No Slack accounts linked yet. Generate a one-time code and DM the bot <code style={codeChipStyle}>{"link <CODE>"}</code>.
        </div>
      )}
    </div>
  );
}

export function SlackSettingsPage({
  config,
  loading = false,
  loadError = null,
  availableBots,
  linkedUsers,
  onSave,
  onTestPing,
  onReconnect,
  onDisconnect,
  onGenerateLinkCode,
  onUnlinkUser,
  onRetryLoad,
}: SlackSettingsPageProps): ReactNode {
  const idPrefix = useId();
  const [trackedConnectionId, setTrackedConnectionId] = useState<string | null>(config?.connectionId ?? null);
  const [trackedSettingsKey, setTrackedSettingsKey] = useState<string>(() => settingsKeyFromConfig(config));
  const [savedBaseline, setSavedBaseline] = useState<EditableSettings>(() => baselineFromConfig(config));
  const [draft, setDraft] = useState<EditableSettings>(() => baselineFromConfig(config));
  const [creds, setCreds] = useState<TypedCredentials>(EMPTY_CREDS);
  const [revealed, setRevealed] = useState<RevealState>(EMPTY_REVEALED);
  const [signingSecretOpen, setSigningSecretOpen] = useState<boolean>(config?.hasSigningSecret === true);
  const [bindingsOpen, setBindingsOpen] = useState<boolean>((config?.botBindings.length ?? 0) > 0);
  const [confirmClear, setConfirmClear] = useState<boolean>(false);
  const [channelInput, setChannelInput] = useState<string>("");
  const [channelInputError, setChannelInputError] = useState<string | null>(null);
  const [bindingChannelInput, setBindingChannelInput] = useState<string>("");
  const [bindingBotInput, setBindingBotInput] = useState<string>(availableBots?.[0]?.id ?? "");
  const [bindingError, setBindingError] = useState<string | null>(null);
  const [saving, setSaving] = useState<boolean>(false);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [saveStatus, setSaveStatus] = useState<string | null>(null);
  const [actionBusy, setActionBusy] = useState<"ping" | "reconnect" | "disconnect" | null>(null);
  const [actionFeedback, setActionFeedback] = useState<{ readonly tone: "neutral" | "error"; readonly text: string } | null>(null);
  const [linkCode, setLinkCode] = useState<SlackLinkCodeResult | null>(null);
  const [generatingLinkCode, setGeneratingLinkCode] = useState<boolean>(false);
  const [linkCodeError, setLinkCodeError] = useState<string | null>(null);
  const [unlinkingUserId, setUnlinkingUserId] = useState<string | null>(null);
  const [unlinkError, setUnlinkError] = useState<string | null>(null);

  const nextConnectionId = config?.connectionId ?? null;
  const nextSettingsKey = settingsKeyFromConfig(config);

  if (nextConnectionId !== trackedConnectionId) {
    const nextBase = baselineFromConfig(config);
    setTrackedConnectionId(nextConnectionId);
    setTrackedSettingsKey(nextSettingsKey);
    setSavedBaseline(nextBase);
    setDraft(nextBase);
    setCreds(EMPTY_CREDS);
    setRevealed(EMPTY_REVEALED);
    setConfirmClear(false);
    setSaveError(null);
    setSaveStatus(null);
    setActionFeedback(null);
    setLinkCode(null);
    setLinkCodeError(null);
    setUnlinkError(null);
    if (config?.hasSigningSecret) setSigningSecretOpen(true);
    if ((config?.botBindings.length ?? 0) > 0) setBindingsOpen(true);
  } else if (nextSettingsKey !== trackedSettingsKey) {
    const nextBase = baselineFromConfig(config);
    const hadUnsavedDraft = !sameEditableSettings(draft, savedBaseline);
    setTrackedSettingsKey(nextSettingsKey);
    setSavedBaseline(nextBase);
    if (!hadUnsavedDraft) setDraft(nextBase);
    if (config?.hasSigningSecret) setSigningSecretOpen(true);
    if ((config?.botBindings.length ?? 0) > 0) setBindingsOpen(true);
  }

  const liveStatus = liveStatusFromConfig(config);
  const isDirty = !sameEditableSettings(draft, savedBaseline) || hasTypedCredentials(creds);
  const hasStoredCredentials = config !== null && (config.hasAppToken || config.hasBotToken || config.hasSigningSecret);
  const isUnconfigured = config === null || (!config.hasAppToken && !config.hasBotToken);
  const statusInfo = STATUS_META[liveStatus.status];
  const connectionError = formatSlackConnectionError(liveStatus.lastError);
  const deliveryError = formatSlackDeliveryError(liveStatus.lastDeliveryError);
  const busy = saving || actionBusy !== null;

  const updateDraft = (patch: Partial<EditableSettings>) => {
    setSaveError(null);
    setSaveStatus(null);
    setDraft((current) => ({ ...current, ...patch }));
  };

  const updateCred = (key: keyof TypedCredentials, value: string) => {
    setSaveError(null);
    setSaveStatus(null);
    setCreds((current) => ({ ...current, [key]: value }));
    if (value.length === 0) setRevealed((current) => (current[key] ? { ...current, [key]: false } : current));
  };

  const addAllowedChannels = () => {
    setChannelInputError(null);
    const merged = mergeAllowedChannelIds(draft.allowedChannelIds, channelInput);
    if (!merged.ok) return setChannelInputError(merged.error);
    updateDraft({ allowedChannelIds: merged.next });
    setChannelInput("");
  };

  const addBotBinding = () => {
    setBindingError(null);
    const added = appendBotBinding(draft.botBindings, bindingChannelInput, bindingBotInput, availableBots);
    if (!added.ok) return setBindingError(added.error);
    updateDraft({ botBindings: added.next });
    setBindingChannelInput("");
  };

  const persistSettings = async (
    payloadSettings: EditableSettings,
    credentialsPatch: SlackCredentialsDraft | undefined,
    successText: string,
    failureFallback: string,
    syncDraft: boolean,
  ) => {
    if (!onSave) return setSaveError("Host Slack settings handler is not connected yet.");
    setSaveError(null);
    setSaveStatus(null);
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
      setSavedBaseline(payloadSettings);
      if (syncDraft) setDraft(payloadSettings);
      else setDraft((current) => ({ ...current, enabled: payloadSettings.enabled }));
      setCreds(EMPTY_CREDS);
      setRevealed(EMPTY_REVEALED);
      setConfirmClear(false);
      setSaveStatus(successText);
    } catch (error) {
      setSaveError(errorMessageOf(error, failureFallback));
    } finally {
      setSaving(false);
    }
  };

  const handleSave = async () => {
    const validationError = validateSlackSettingsDraft(draft, creds, config);
    if (validationError) {
      setSaveStatus(null);
      return setSaveError(validationError);
    }
    await persistSettings(draft, buildCredentialsPatch(creds), "Slack settings saved.", "Could not save Slack settings. Try again.", true);
  };

  const handleConfirmClearCredentials = async () => {
    if (!config) return;
    await persistSettings(
      { ...savedBaseline, enabled: false },
      { clearCredentials: true },
      "Saved Slack credentials cleared and connection disabled.",
      "Could not clear saved credentials. Try again.",
      false,
    );
  };

  const handleReset = () => {
    setDraft(savedBaseline);
    setCreds(EMPTY_CREDS);
    setRevealed(EMPTY_REVEALED);
    setChannelInput("");
    setChannelInputError(null);
    setBindingChannelInput("");
    setBindingError(null);
    setConfirmClear(false);
    setSaveError(null);
    setSaveStatus(null);
  };

  const handleGenerateLinkCode = async () => {
    if (!config || !onGenerateLinkCode) return;
    setGeneratingLinkCode(true);
    setLinkCodeError(null);
    try {
      setLinkCode(await onGenerateLinkCode(config.connectionId));
    } catch (error) {
      setLinkCode(null);
      setLinkCodeError(errorMessageOf(error, "Could not generate a link code. Try again."));
    } finally {
      setGeneratingLinkCode(false);
    }
  };

  const handleUnlinkUser = async (slackUserId: string) => {
    if (!config || !onUnlinkUser) return;
    setUnlinkingUserId(slackUserId);
    setUnlinkError(null);
    try {
      await onUnlinkUser(config.connectionId, slackUserId);
    } catch (error) {
      setUnlinkError(errorMessageOf(error, `Could not unlink Slack user ${slackUserId}. Try again.`));
    } finally {
      setUnlinkingUserId(null);
    }
  };

  const runAction = async (kind: "ping" | "reconnect" | "disconnect") => {
    if (!config) return;
    setActionBusy(kind);
    setActionFeedback(null);
    try {
      if (kind === "ping" && onTestPing) {
        setActionFeedback(formatSlackPingFeedback(await onTestPing(config.connectionId)));
      } else if (kind === "reconnect" && onReconnect) {
        await onReconnect(config.connectionId);
        setActionFeedback({ tone: "neutral", text: "Reconnect requested for this Slack connection." });
      } else if (kind === "disconnect" && onDisconnect) {
        await onDisconnect(config.connectionId);
        setActionFeedback({ tone: "neutral", text: "Slack connection disconnected." });
      }
    } catch (error) {
      const fallback = kind === "ping" ? "Slack ping failed. Try again." : kind === "reconnect" ? "Could not reconnect to Slack. Try again." : "Could not disconnect Slack. Try again.";
      setActionFeedback({ tone: "error", text: errorMessageOf(error, fallback) });
    } finally {
      setActionBusy(null);
    }
  };

  const botNameById = (botId: string): string => {
    const match = availableBots?.find((bot) => bot.id === botId);
    return match ? `${match.name} (${match.id})` : botId;
  };

  const submitOnEnter = (fn: () => void) => (event: KeyboardEvent<HTMLInputElement>) => {
    if (event.key === "Enter") {
      event.preventDefault();
      fn();
    }
  };

  const customCeilingOption = !isKnownRuntimeMode(draft.unlinkedRuntimeModeCeiling) ? draft.unlinkedRuntimeModeCeiling : null;

  return (
    <div data-settings-page="slack" style={{ backgroundColor: "var(--goat2-canvas, #FFFFFF)", display: "flex", flex: "1 1 0%", justifyContent: "center", minWidth: 0, overflow: "auto" }}>
      <style>{SCOPED_STYLES}</style>
      <div style={{ boxSizing: "border-box", width: "100%", maxWidth: 720, padding: "28px 32px 48px", ...colGap(0) }}>
        <header style={{ ...colGap(4), marginBottom: 18 }}>
          <h1 style={{ ...text(20, INK, 600), margin: 0, textWrap: "balance" }}>Slack</h1>
          <p style={{ ...text(13, MUTED), margin: 0, maxWidth: "65ch" }}>
            Receive @mentions and direct messages from Slack and reply in the same thread.
          </p>
        </header>

        {loading && config === null ? (
          <SlackLoadingSkeleton />
        ) : loadError && config === null ? (
          <section role="alert" aria-label="Slack settings load error" data-slack-load-error="" style={{ ...cardStyle, borderColor: DANGER_BORDER, backgroundColor: SURFACE }}>
            <div style={text(14, INK, 600)}>Could not load Slack settings</div>
            <p style={{ ...text(13, MUTED), margin: 0 }}>{loadError}</p>
            {onRetryLoad ? <div><Button onClick={onRetryLoad} label="Retry loading Slack settings">Retry</Button></div> : null}
          </section>
        ) : (
          <>
            {isUnconfigured ? (
              <section aria-label="Slack setup overview" data-slack-empty-onboarding="" style={{ ...cardStyle, marginBottom: 14 }}>
                <div style={text(14, INK, 600)}>Connect a Slack app with Socket Mode</div>
                <p style={{ ...text(13, MUTED), margin: 0, maxWidth: "65ch" }}>
                  Add your App-Level Token (xapp-) and Bot User OAuth Token (xoxb-) below, then save to start receiving
                  mentions and direct messages. Linked accounts only is enabled by default so unlinked workspace members
                  cannot start runs until you explicitly allow them.
                </p>
              </section>
            ) : null}

            <Section title="Connection status">
              <div style={cardStyle} data-slack-status-card="">
                <div style={rowBetween}>
                  <div style={{ ...rowCenter, minWidth: 0 }}>
                    <DotMark dot={statusInfo.dot} />
                    <span data-slack-status-label="" style={text(14, INK, 600)}>{statusInfo.label}</span>
                    {liveStatus.teamId ? <span data-slack-team-id="" style={pillStyle("subtle")}>Workspace {liveStatus.teamId}</span> : null}
                    {liveStatus.botUserId ? <span data-slack-bot-user-id="" style={pillStyle("subtle")}>Bot {liveStatus.botUserId}</span> : null}
                  </div>
                  <div style={rowCenter}>
                    <span style={text(12, MUTED)}>{draft.enabled ? "Enabled" : "Disabled"}</span>
                    <Toggle on={draft.enabled} onChange={(next) => updateDraft({ enabled: next })} disabled={busy} label="Enable Slack connection" />
                  </div>
                </div>

                {liveStatus.lease ? (
                  <div data-slack-lease-info="" style={{ ...rowBetween, ...boxStyle(BORDER) }}>
                    <div style={{ ...colGap(2), minWidth: 0 }}>
                      <div style={{ ...text(12, INK, 500), fontFamily: MONO }}>{liveStatus.lease.leaseKey}</div>
                      <div style={{ ...text(12, MUTED), fontVariantNumeric: "tabular-nums" }}>
                        Holder {liveStatus.lease.holderMachineId ?? "unassigned"} · seq {liveStatus.lease.leaseSeq}
                      </div>
                    </div>
                    <span style={pillStyle("neutral")}>{liveStatus.lease.active ? "Lease active" : "Lease inactive"}</span>
                  </div>
                ) : null}

                {connectionError ? (
                  <div role="alert" data-slack-connection-error="" style={{ ...rowBetween, ...boxStyle(DANGER_BORDER) }}>
                    <span style={text(12, DANGER)}>{connectionError}</span>
                    {config && onReconnect ? (
                      <Button onClick={() => void runAction("reconnect")} disabled={busy} label="Reconnect Slack after error">Reconnect</Button>
                    ) : null}
                  </div>
                ) : null}

                {deliveryError ? (
                  <div role="alert" data-slack-delivery-error="" style={{ ...boxStyle(BORDER_STRONG), ...text(12, WARN) }}>{deliveryError}</div>
                ) : null}

                {config ? (
                  <div style={rowCenter}>
                    <Button onClick={() => void runAction("ping")} disabled={busy || !onTestPing} label="Test Slack connection">
                      {actionBusy === "ping" ? "Testing..." : "Test ping"}
                    </Button>
                    <Button onClick={() => void runAction("reconnect")} disabled={busy || !onReconnect} label="Reconnect Slack">
                      {actionBusy === "reconnect" ? "Reconnecting..." : "Reconnect"}
                    </Button>
                    <Button
                      onClick={() => void runAction("disconnect")}
                      disabled={busy || !onDisconnect || (!config.enabled && liveStatus.status === "disabled")}
                      label="Disconnect Slack"
                    >
                      {actionBusy === "disconnect" ? "Disconnecting..." : "Disconnect"}
                    </Button>
                  </div>
                ) : null}

                {actionFeedback ? (
                  <div role={actionFeedback.tone === "error" ? "alert" : "status"} data-slack-action-feedback="" style={text(12, actionFeedback.tone === "error" ? DANGER : MUTED)}>
                    {actionFeedback.text}
                  </div>
                ) : null}
              </div>
            </Section>

            <Section title="Identity and access policy">
              <div role="radiogroup" aria-label="Identity and access policy" style={colGap(8)}>
                {AUTH_MODE_OPTIONS.map((option) => {
                  const selected = draft.authMode === option.value;
                  return (
                    <button
                      key={option.value}
                      type="button"
                      role="radio"
                      aria-checked={selected}
                      disabled={busy}
                      data-auth-mode={option.value}
                      onClick={() => updateDraft({ authMode: option.value })}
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
                        <span style={text(13, INK, selected ? 600 : 500)}>{option.heading}</span>
                        <span style={text(12, MUTED)}>{option.description}</span>
                      </span>
                    </button>
                  );
                })}
              </div>

              {draft.authMode === "workspace" ? (
                <div data-unlinked-ceiling-panel="" style={{ ...cardStyle, marginTop: 4 }}>
                  <div style={colGap(6)}>
                    <label htmlFor={`${idPrefix}-unlinked-ceiling`} style={text(13, INK, 500)}>Unlinked runtime mode ceiling</label>
                    <div style={text(12, MUTED)}>Maximum execution level allowed for Slack users without a linked GOAT account.</div>
                    <select
                      id={`${idPrefix}-unlinked-ceiling`}
                      aria-label="Unlinked runtime mode ceiling"
                      disabled={busy}
                      value={draft.unlinkedRuntimeModeCeiling}
                      onChange={(e) => updateDraft({ unlinkedRuntimeModeCeiling: e.target.value })}
                      style={{ ...inputStyle(busy), cursor: busy ? "default" : "pointer" }}
                    >
                      {UNLINKED_MODE_OPTIONS.map((opt) => <option key={opt.value} value={opt.value}>{opt.label}</option>)}
                      {customCeilingOption ? <option value={customCeilingOption}>{customCeilingOption}</option> : null}
                    </select>
                  </div>
                  <div role="note" style={{ ...boxStyle(BORDER_STRONG), ...text(12, draft.unlinkedRuntimeModeCeiling === "full-access" ? WARN : MUTED) }}>
                    {draft.unlinkedRuntimeModeCeiling === "full-access"
                      ? "Caution: Full access lets any unlinked workspace member run tools and edits without approval prompts."
                      : "Caution: Unlinked workspace members can initiate sessions capped at the selected runtime mode ceiling."}
                  </div>
                </div>
              ) : null}

              <AccountLinkingPanel
                authMode={draft.authMode}
                hasConnection={config !== null}
                busy={busy}
                linkedUsers={linkedUsers ?? []}
                linkCode={linkCode}
                generatingLinkCode={generatingLinkCode}
                linkCodeError={linkCodeError}
                unlinkingUserId={unlinkingUserId}
                unlinkError={unlinkError}
                canGenerateLinkCode={onGenerateLinkCode !== undefined}
                canUnlinkUser={onUnlinkUser !== undefined}
                onGenerateLinkCode={() => void handleGenerateLinkCode()}
                onUnlinkUser={(slackUserId) => void handleUnlinkUser(slackUserId)}
              />
            </Section>

            <Section title="Credentials">
              <div style={text(12, MUTED)}>
                Tokens are stored write-only on the host and never displayed again. Leave a stored field blank to keep its existing value.
              </div>
              <div style={cardStyle}>
                <CredentialField
                  id={`${idPrefix}-app-token`} fieldKey="appToken" label="App-Level Token"
                  description="Opens the Socket Mode connection. Requires the connections:write scope."
                  stored={config?.hasAppToken === true} placeholder="xapp-..." value={creds.appToken}
                  revealed={revealed.appToken} disabled={busy}
                  onChange={(v) => updateCred("appToken", v)} onToggleReveal={() => setRevealed((p) => ({ ...p, appToken: !p.appToken }))}
                />
                <CredentialField
                  id={`${idPrefix}-bot-token`} fieldKey="botToken" label="Bot User OAuth Token"
                  description="Reads mentions and direct messages and posts replies. Requires chat:write, app_mentions:read, and im:history."
                  stored={config?.hasBotToken === true} placeholder="xoxb-..." value={creds.botToken}
                  revealed={revealed.botToken} disabled={busy}
                  onChange={(v) => updateCred("botToken", v)} onToggleReveal={() => setRevealed((p) => ({ ...p, botToken: !p.botToken }))}
                />
                <div style={{ borderTop: `1px solid ${LINE}`, paddingTop: 10, ...colGap(10) }}>
                  <div style={rowBetween}>
                    <button type="button" aria-expanded={signingSecretOpen} onClick={() => setSigningSecretOpen((o) => !o)} style={disclosureBtnStyle}>
                      <Chevron open={signingSecretOpen} />
                      <span>Signing Secret (optional)</span>
                    </button>
                    {config?.hasSigningSecret ? (
                      <span data-credential-stored="signingSecret" style={pillStyle("neutral")}>Stored</span>
                    ) : (
                      <span style={text(11, FAINT)}>Only needed for HTTP webhook verification</span>
                    )}
                  </div>
                  {signingSecretOpen ? (
                    <CredentialField
                      id={`${idPrefix}-signing-secret`} fieldKey="signingSecret" label="Signing Secret"
                      description="Verifies Slack request signatures when HTTP callback routes are enabled."
                      stored={config?.hasSigningSecret === true} placeholder="Enter signing secret" value={creds.signingSecret}
                      revealed={revealed.signingSecret} disabled={busy}
                      onChange={(v) => updateCred("signingSecret", v)} onToggleReveal={() => setRevealed((p) => ({ ...p, signingSecret: !p.signingSecret }))}
                    />
                  ) : null}
                </div>

                {hasStoredCredentials ? (
                  <div style={{ borderTop: `1px solid ${LINE}`, paddingTop: 12, ...colGap(8) }}>
                    {confirmClear ? (
                      <div data-clear-credentials-confirm="" style={{ ...rowBetween, ...boxStyle(DANGER_BORDER) }}>
                        <span style={text(12, INK)}>Clear all saved Slack tokens and disable this connection?</span>
                        <div style={rowCenter}>
                          <Button onClick={() => setConfirmClear(false)} disabled={busy} label="Cancel clearing saved credentials">Cancel</Button>
                          <Button onClick={() => void handleConfirmClearCredentials()} disabled={busy} label="Confirm clearing saved credentials">Confirm clear</Button>
                        </div>
                      </div>
                    ) : (
                      <div style={rowBetween}>
                        <span style={text(12, MUTED)}>Remove all saved tokens from this host and turn Slack off.</span>
                        <Button danger onClick={() => setConfirmClear(true)} disabled={busy} label="Clear saved credentials">Clear saved credentials</Button>
                      </div>
                    )}
                  </div>
                ) : null}
              </div>
            </Section>

            <Section title="Channel scope and bot bindings">
              <div style={cardStyle}>
                <div style={colGap(8)}>
                  <div style={text(13, INK, 500)}>Channel scope</div>
                  <div style={text(12, MUTED)}>Direct messages always work for permitted users. Choose which channels the bot listens in.</div>
                  <div role="radiogroup" aria-label="Slack channel scope" style={rowCenter}>
                    {SCOPE_OPTIONS.map((option) => {
                      const selected = draft.channelScope === option.value;
                      return (
                        <button
                          key={option.value} type="button" role="radio" aria-checked={selected} disabled={busy}
                          data-channel-scope={option.value} onClick={() => updateDraft({ channelScope: option.value })}
                          style={{
                            boxSizing: "border-box", padding: "7px 12px", borderRadius: 8,
                            border: `1px solid ${selected ? INK : BORDER_STRONG}`, backgroundColor: selected ? SURFACE_MUTED : SURFACE,
                            cursor: busy ? "default" : "pointer", ...text(13, INK, selected ? 600 : 500),
                          }}
                        >
                          {option.label}
                        </button>
                      );
                    })}
                  </div>
                </div>

                {draft.channelScope === "listed" ? (
                  <div data-channel-allowlist="" style={{ borderTop: `1px solid ${LINE}`, paddingTop: 12, ...colGap(10) }}>
                    <label htmlFor={`${idPrefix}-allow-channel`} style={text(13, INK, 500)}>Allowed channel IDs</label>
                    <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                      <input
                        id={`${idPrefix}-allow-channel`} type="text" aria-label="Add allowed Slack channel ID"
                        placeholder="C0123456789" disabled={busy} value={channelInput}
                        onChange={(e) => { setChannelInputError(null); setChannelInput(e.target.value); }}
                        onKeyDown={submitOnEnter(addAllowedChannels)}
                        style={{ ...inputStyle(busy), flex: "1 1 0%", fontFamily: MONO }}
                      />
                      <Button onClick={addAllowedChannels} disabled={busy} label="Add allowed channel">Add channel</Button>
                    </div>
                    <ErrorLine error={channelInputError} />
                    {draft.allowedChannelIds.length > 0 ? (
                      <ul aria-label="Allowed Slack channels" style={{ listStyle: "none", margin: 0, padding: 0, display: "flex", flexWrap: "wrap", gap: 6 }}>
                        {draft.allowedChannelIds.map((channelId) => (
                          <li key={channelId} style={{ display: "inline-flex", alignItems: "center", gap: 6, padding: "3px 8px", borderRadius: 6, border: `1px solid ${BORDER_STRONG}`, backgroundColor: SURFACE }}>
                            <span style={{ ...text(12, INK, 500), fontFamily: MONO }}>{channelId}</span>
                            <button
                              type="button" disabled={busy} aria-label={`Remove channel ${channelId}`}
                              onClick={() => updateDraft({ allowedChannelIds: draft.allowedChannelIds.filter((c) => c !== channelId) })}
                              style={{ all: "unset", cursor: busy ? "default" : "pointer", ...text(12, MUTED, 600), paddingInline: 2 }}
                            >
                              ×
                            </button>
                          </li>
                        ))}
                      </ul>
                    ) : (
                      <div style={text(12, FAINT)}>No channels added yet. Add at least one channel ID (for example C0123456789) before saving.</div>
                    )}
                  </div>
                ) : null}

                <div style={{ borderTop: `1px solid ${LINE}`, paddingTop: 12, ...colGap(10) }}>
                  <div style={rowBetween}>
                    <button type="button" aria-expanded={bindingsOpen} onClick={() => setBindingsOpen((o) => !o)} style={disclosureBtnStyle}>
                      <Chevron open={bindingsOpen} />
                      <span>Channel bot bindings</span>
                    </button>
                    <span data-binding-count="" style={{ ...pillStyle("subtle"), fontVariantNumeric: "tabular-nums" }}>
                      {draft.botBindings.length} / {SLACK_BOT_BINDING_LIMIT}
                    </span>
                  </div>
                  {!bindingsOpen ? (
                    <div style={text(12, MUTED)}>Optional: route specific Slack channels to dedicated bot profiles.</div>
                  ) : (
                    <div data-bot-bindings-panel="" style={colGap(10)}>
                      <div style={text(12, MUTED)}>Route mentions in a specific channel to a named bot profile. Each channel can bind to one bot.</div>
                      <div style={rowCenter}>
                        <input
                          type="text" aria-label="Binding channel ID" placeholder="C0123456789"
                          disabled={busy || draft.botBindings.length >= SLACK_BOT_BINDING_LIMIT}
                          value={bindingChannelInput}
                          onChange={(e) => { setBindingError(null); setBindingChannelInput(e.target.value); }}
                          onKeyDown={submitOnEnter(addBotBinding)}
                          style={{ ...inputStyle(busy), flex: "1 1 160px", fontFamily: MONO }}
                        />
                        {availableBots && availableBots.length > 0 ? (
                          <select
                            aria-label="Binding bot"
                            disabled={busy || draft.botBindings.length >= SLACK_BOT_BINDING_LIMIT}
                            value={bindingBotInput || availableBots[0]?.id || ""}
                            onChange={(e) => { setBindingError(null); setBindingBotInput(e.target.value); }}
                            style={{ ...inputStyle(busy), cursor: busy ? "default" : "pointer", flex: "1 1 180px" }}
                          >
                            {availableBots.map((bot) => <option key={bot.id} value={bot.id}>{bot.name}</option>)}
                          </select>
                        ) : (
                          <input
                            type="text" aria-label="Binding bot ID" placeholder="bot-id"
                            disabled={busy || draft.botBindings.length >= SLACK_BOT_BINDING_LIMIT}
                            value={bindingBotInput}
                            onChange={(e) => { setBindingError(null); setBindingBotInput(e.target.value); }}
                            onKeyDown={submitOnEnter(addBotBinding)}
                            style={{ ...inputStyle(busy), flex: "1 1 180px", fontFamily: MONO }}
                          />
                        )}
                        <Button onClick={addBotBinding} disabled={busy || draft.botBindings.length >= SLACK_BOT_BINDING_LIMIT} label="Add channel bot binding">
                          Add binding
                        </Button>
                      </div>
                      <ErrorLine error={bindingError} />
                      {draft.botBindings.length > 0 ? (
                        <div role="list" aria-label="Configured channel bot bindings" style={{ border: `1px solid ${BORDER}`, borderRadius: 8, backgroundColor: SURFACE, overflow: "hidden" }}>
                          {draft.botBindings.map((binding, index) => (
                            <div key={binding.channelId} role="listitem" style={{ ...rowBetween, padding: "8px 12px", borderBottom: index < draft.botBindings.length - 1 ? `1px solid ${LINE}` : undefined }}>
                              <div style={{ ...rowCenter, minWidth: 0 }}>
                                <span style={{ ...text(12, INK, 500), fontFamily: MONO }}>{binding.channelId}</span>
                                <span style={text(12, FAINT)}>→</span>
                                <span style={text(12, MUTED)}>{botNameById(binding.botId)}</span>
                              </div>
                              <Button
                                onClick={() => { setBindingError(null); updateDraft({ botBindings: draft.botBindings.filter((b) => b.channelId !== binding.channelId) }); }}
                                disabled={busy} label={`Remove binding for ${binding.channelId}`}
                              >
                                Remove
                              </Button>
                            </div>
                          ))}
                        </div>
                      ) : (
                        <div style={text(12, FAINT)}>No channel bot bindings configured.</div>
                      )}
                    </div>
                  )}
                </div>
              </div>
            </Section>

            <Section title="Save changes" last>
              <div data-slack-save-bar="" style={rowBetween}>
                <div style={{ ...colGap(4), minWidth: 0 }}>
                  {saveError ? (
                    <ErrorLine error={saveError} />
                  ) : saveStatus ? (
                    <div role="status" data-slack-save-status="" style={text(12, MUTED)}>{saveStatus}</div>
                  ) : (
                    <div style={text(12, isDirty ? INK : MUTED)}>{isDirty ? "You have unsaved changes." : "All changes saved."}</div>
                  )}
                </div>
                <div style={rowCenter}>
                  <Button onClick={handleReset} disabled={busy || !isDirty} label="Reset unsaved Slack changes">Reset</Button>
                  <Button primary onClick={() => void handleSave()} disabled={busy || (!isDirty && config !== null)} label="Save Slack settings">
                    {saving ? "Saving..." : "Save settings"}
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

/** Zero-arg router entry for Settings > Slack; renders unconfigured linked-policy state until host RPC is wired. */
export function SlackSettingsMain(props: Partial<SlackSettingsPageProps> = {}): ReactNode {
  return <SlackSettingsPage {...props} config={props.config ?? null} />;
}

export default SlackSettingsMain;
