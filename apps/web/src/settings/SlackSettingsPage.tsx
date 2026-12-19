import { HostErrorText } from "../i18n/HostErrorText";
import { useId, useState, type KeyboardEvent, type ReactNode } from "react";
import type { ChannelConnectionConfig } from "@goat2/client/bot-channels";
import { useWebT } from "../i18n/index.ts";
import { Button, Chevron, DotMark, ErrorLine, FAINT, INK, LINE, MUTED, Section, Toggle, text } from "../providers/ui.tsx";
import type { SlackHostPort } from "./slackHostAdapter.ts";
import type { BotChannelHostPort } from "./botChannelHostAdapter.ts";
import { ChannelByobConnectionsList, ChannelDisclosure } from "./ChannelCommonParts.tsx";
import { AccountLinkingPanel } from "./SlackAccountLinkingPanel.tsx";
import { SlackWorkspacesPanel } from "./SlackWorkspacesPanel.tsx";
import {
  AUTH_MODE_OPTIONS, EMPTY_CREDS, EMPTY_REVEALED, SCOPE_OPTIONS, SLACK_BOT_BINDING_LIMIT, STATUS_META, UNLINKED_MODE_OPTIONS,
  appendBotBinding, baselineFromConfig, buildCredentialsPatch, errorMessageOf, formatSlackConnectionError,
  formatSlackDeliveryError, formatSlackPingFeedback, hasTypedCredentials, initialSlackSetupStep, isKnownRuntimeMode,
  liveStatusFromConfig, mergeAllowedChannelIds, sameEditableSettings, settingsKeyFromConfig, slackChannelLabel,
  slackNeedsSetup, slackSetupChecks, validateSlackSettingsDraft,
  type EditableSettings, type RevealState, type SlackAuthMode, type SlackCredentialsDraft,
  type SlackLinkCodeResult, type SlackLinkedUser, type SlackSettingsPageProps, type SlackSetupStep, type TypedCredentials,
} from "./slackSettingsModel.ts";
import { swapSlackTokens, type SlackTokenField } from "./slackManifest.ts";
import { CredentialField, SlackChannelPicker, SlackManifestPanel, TokenCheckNotice } from "./SlackSetupParts.tsx";
import { SlackSetupWizard } from "./SlackSetupWizard.tsx";
import { SlackToolOptInsPanel } from "./SlackToolOptInsPanel.tsx";
import { SlackScopeNotice } from "./SlackScopeNotice.tsx";
import { SlackLogo } from "../bot-home/BotChromeChips.tsx";
import { useSlackChannelList } from "./useSlackChannelList.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import {
  BORDER, BORDER_STRONG, DANGER, DANGER_BORDER, MONO, SURFACE, SURFACE_MUTED, WARN, boxStyle, cardStyle, choicePillStyle,
  codeChipStyle, colGap, disclosureBtnStyle, inputStyle, pillStyle, rowBetween, rowCenter,
} from "./slackSettingsStyles.ts";

export {
  DEFAULT_SLACK_AUTH_MODE, DEFAULT_SLACK_UNLINKED_RUNTIME_MODE, SETTINGS_SLACK_PATH, SLACK_BOT_BINDING_LIMIT,
  formatSlackConnectionError, formatSlackDeliveryError, isValidSlackChannelId, normalizeSlackChannelId,
} from "./slackSettingsModel.ts";

export type {
  RuntimeMode, SlackAuthMode, SlackBotBinding, SlackBotOption, SlackChannelOption, SlackChannelScope, SlackConnectionConfig,
  SlackConnectionStatus, SlackCredentialsDraft, SlackDeliveryError, SlackLeaseState, SlackLinkCodeResult,
  SlackLinkedUser, SlackPingResult, SlackSettingsPageProps, SlackSettingsSavePayload, SlackUnlinkedRuntimeMode,
} from "./slackSettingsModel.ts";

const SCOPED_STYLES = `
[data-settings-page="slack"] :is(button, input, select, a, pre, [role="switch"], [role="radio"]):focus-visible {
  outline: 2px solid var(--goat2-focus-ring, var(--signal-needs, #0169CC)) !important; outline-offset: 2px !important;
}
[data-settings-page="slack"] button:hover:not(:disabled):not([data-danger-button]) {
  background-color: var(--surface-row-hover, rgba(0, 0, 0, 0.038));
}
[data-settings-page="slack"] [data-danger-button]:hover:not(:disabled) {
  background-color: color-mix(in srgb, var(--goat2-danger, #D83A3A) 8%, transparent);
}`;

function SkeletonBlock({ width, height }: { readonly width: string | number; readonly height: number }) {
  return <div aria-hidden="true" style={{ width, height, borderRadius: 6, backgroundColor: SURFACE_MUTED }} />;
}

function SlackLoadingSkeleton() {
  const t = useWebT();
  return (
    <div role="status" aria-busy="true" aria-label={t("settings.slack.loading.aria")} data-slack-loading="" style={colGap(16)}>
      <div style={text(13, MUTED)}>{t("settings.slack.loading.text")}</div>
      <div style={cardStyle}>
        <div style={rowBetween}><SkeletonBlock width={140} height={18} /><SkeletonBlock width={36} height={18} /></div>
        <SkeletonBlock width="70%" height={14} />
        <div style={rowCenter}><SkeletonBlock width={84} height={28} /><SkeletonBlock width={84} height={28} /></div>
      </div>
    </div>
  );
}

export interface SlackSettingsPageExtendedProps extends SlackSettingsPageProps {
  readonly botChannelPort?: BotChannelHostPort | null | undefined;
  readonly workspaceToolsPort?: SlackHostPort | null | undefined;
  readonly workspaces?: readonly ChannelConnectionConfig[] | undefined;
  readonly onUpsertWorkspace?: ((connection: ChannelConnectionConfig) => void) | undefined;
  readonly onRemoveWorkspace?: ((connectionId: string) => void) | undefined;
  readonly onReloadWorkspaces?: (() => void) | undefined;
}

export function SlackSettingsPage({
  config, loading = false, loadError = null, availableBots, availableChannels, onListChannels, linkedUsers,
  onSave, onTestPing, onReconnect, onDisconnect, onGenerateLinkCode, onUnlinkUser, onSaveToolOptIns, onSaveUserToken, onRetryLoad,
  botChannelPort, workspaceToolsPort, workspaces, onUpsertWorkspace, onRemoveWorkspace, onReloadWorkspaces,
}: SlackSettingsPageExtendedProps): ReactNode {
  const t = useWebT();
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
  const [setupStep, setSetupStep] = useState<SlackSetupStep>(() => initialSlackSetupStep(config));
  // Tokens were saved from the wizard on this visit: Step 3 (checks, link code) stays until Finish.
  const [setupConnected, setSetupConnected] = useState<boolean>(false);
  const [tokenMoved, setTokenMoved] = useState<string | null>(null);
  const [setupManifestOpen, setSetupManifestOpen] = useState<boolean>(false);
  const [byobOpen, setByobOpen] = useState<boolean>(() => config !== null && (config.hasAppToken || config.hasBotToken));
  const [addingNewByob, setAddingNewByob] = useState<boolean>(false);
  const [editingByobId, setEditingByobId] = useState<string | null>(null);
  const slackByobConnections = (workspaces ?? []).filter((w) => w.mode === "byob");
  const activeSlackByob = editingByobId
    ? slackByobConnections.find((w) => w.connectionId === editingByobId) ?? null
    : null;

  // A legacy singleton must never edit a different BYOB row, or duplicate a team-bound editor.
  const showLegacyTools = !botChannelPort || (
    !addingNewByob && (!editingByobId || editingByobId === config?.connectionId) &&
    !workspaces?.some((w) => w.slackToolOptIns !== undefined)
  );

  const manifestWorkspace = activeSlackByob ?? slackByobConnections.find((w) => w.connectionId === config?.connectionId);
  const nextConnectionId = config?.connectionId ?? null;
  const nextSettingsKey = settingsKeyFromConfig(config);

  if (nextConnectionId !== trackedConnectionId) {
    const nextBase = baselineFromConfig(config);
    setTrackedConnectionId(nextConnectionId); setTrackedSettingsKey(nextSettingsKey);
    setSavedBaseline(nextBase); setDraft(nextBase); setCreds(EMPTY_CREDS); setRevealed(EMPTY_REVEALED);
    setConfirmClear(false); setSaveError(null); setSaveStatus(null); setActionFeedback(null);
    setLinkCode(null); setLinkCodeError(null); setUnlinkError(null); setTokenMoved(null);
    if (slackNeedsSetup(config)) setSetupStep(initialSlackSetupStep(config));
    if (config?.hasSigningSecret) setSigningSecretOpen(true);
    if ((config?.botBindings.length ?? 0) > 0) setBindingsOpen(true);
  } else if (nextSettingsKey !== trackedSettingsKey) {
    const nextBase = baselineFromConfig(config);
    const hadUnsavedDraft = !sameEditableSettings(draft, savedBaseline);
    setTrackedSettingsKey(nextSettingsKey); setSavedBaseline(nextBase);
    if (!hadUnsavedDraft) setDraft(nextBase);
    if (config?.hasSigningSecret) setSigningSecretOpen(true);
    if ((config?.botBindings.length ?? 0) > 0) setBindingsOpen(true);
  }

  const liveStatus = liveStatusFromConfig(config);
  const isDirty = !sameEditableSettings(draft, savedBaseline) || hasTypedCredentials(creds);
  const hasStoredCredentials = !addingNewByob && config !== null && (config.hasAppToken || config.hasBotToken || config.hasSigningSecret);
  const needsSetup = slackNeedsSetup(config);
  const showWizard = !addingNewByob && (needsSetup || setupConnected);
  const statusInfo = STATUS_META[liveStatus.status];
  const connectionError = formatSlackConnectionError(liveStatus.lastError);
  const deliveryError = formatSlackDeliveryError(liveStatus.lastDeliveryError);
  const busy = saving || actionBusy !== null;
  // Channels the host lists once Slack is connected; a host that cannot list them leaves manual IDs (and the prop's list).
  const channelList = useSlackChannelList(onListChannels, config?.connectionId ?? null, liveStatus.status === "connected");
  const channelOptions = channelList.channels ?? availableChannels;

  const updateDraft = (patch: Partial<EditableSettings>) => {
    setSaveError(null);
    setSaveStatus(null);
    setDraft((current) => ({ ...current, ...patch }));
  };

  const updateCred = (key: keyof TypedCredentials, value: string) => {
    setSaveError(null);
    setSaveStatus(null);
    setTokenMoved(null);
    setCreds((current) => ({ ...current, [key]: value }));
    if (value.length === 0) setRevealed((current) => (current[key] ? { ...current, [key]: false } : current));
  };

  // One click puts a token pasted into the wrong field where it belongs (both, when they were crossed).
  const swapToken = (from: SlackTokenField) => {
    const next = swapSlackTokens(creds, from);
    if (!next) return;
    const crossed = next[from].length > 0;
    setCreds(next);
    setRevealed(EMPTY_REVEALED);
    setSaveError(null);
    setTokenMoved(
      crossed
        ? t("settings.slack.token.swapped")
        : t(from === "appToken" ? "settings.slack.token.movedToBot" : "settings.slack.token.movedToApp"),
    );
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
  ): Promise<boolean> => {
    const useUnifiedByob = botChannelPort !== null && botChannelPort !== undefined && (addingNewByob || editingByobId !== null);
    if (!onSave && !useUnifiedByob) {
      setSaveError(t("settings.slack.save.notConnected"));
      return false;
    }
    setSaveError(null);
    setSaveStatus(null);
    setSaving(true);
    return await (async () => {
      try {
        if (useUnifiedByob && botChannelPort) {
          const snapshot = await botChannelPort.configureByob({
            platform: "slack",
            ...(!addingNewByob && editingByobId ? { connectionId: editingByobId } : {}),
            enabled: payloadSettings.enabled,
            authMode: payloadSettings.authMode,
            unlinkedRuntimeModeCeiling: payloadSettings.unlinkedRuntimeModeCeiling,
            channelScope: payloadSettings.channelScope,
            allowedScopeIds: [...payloadSettings.allowedChannelIds],
            botBindings: payloadSettings.botBindings.map((item) => ({
              scopeId: item.channelId,
              botId: item.botId,
            })),
            ...(credentialsPatch
              ? {
                  credentials: {
                    ...(credentialsPatch.appToken ? { appToken: credentialsPatch.appToken } : {}),
                    ...(credentialsPatch.botToken ? { botToken: credentialsPatch.botToken } : {}),
                    ...(credentialsPatch.signingSecret ? { signingSecret: credentialsPatch.signingSecret } : {}),
                    clearCredentials: credentialsPatch.clearCredentials === true,
                  },
                }
              : {}),
          });
          onUpsertWorkspace?.(snapshot.connection);
          setAddingNewByob(false);
          setEditingByobId(snapshot.connection.connectionId);
        } else if (onSave) {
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
        }
        if (!useUnifiedByob) {
          setSavedBaseline(payloadSettings);
        }
        if (syncDraft) setDraft(payloadSettings);
        else setDraft((current) => ({ ...current, enabled: payloadSettings.enabled }));
        setCreds(EMPTY_CREDS);
        setRevealed(EMPTY_REVEALED);
        setConfirmClear(false);
        setSaveStatus(successText);
        return true;
      } catch (error) {
        setSaveError(errorMessageOf(error, failureFallback));
        return false;
      }
    })().finally(() => setSaving(false));
  };

  const handleSave = async () => {
    const validationError = validateSlackSettingsDraft(draft, creds, addingNewByob ? null : config);
    if (validationError) {
      setSaveStatus(null);
      return setSaveError(validationError);
    }
    await persistSettings(draft, buildCredentialsPatch(creds), t("settings.slack.save.saved"), t("settings.slack.save.failed"), true);
  };

  // Step 2's Connect: both tokens (typed or stored), Slack turned on, with the access and channel policy shown below.
  const handleSetupConnect = async () => {
    const next = { ...draft, enabled: true };
    const validationError = validateSlackSettingsDraft(next, creds, addingNewByob ? null : config);
    if (validationError) {
      setSaveStatus(null);
      return setSaveError(validationError);
    }
    const saved = await persistSettings(next, buildCredentialsPatch(creds), t("settings.slack.save.saved"), t("settings.slack.setup.connectFailed"), true);
    if (saved) {
      setSetupConnected(true);
      setSetupStep(3);
      setTokenMoved(null);
    }
  };

  const finishSetup = () => {
    setSetupConnected(false);
    setActionFeedback(null);
    setSaveStatus(null);
  };

  const handleConfirmClearCredentials = async () => {
    if (!config) return;
    await persistSettings(
      { ...savedBaseline, enabled: false },
      { clearCredentials: true },
      t("settings.slack.clear.done"),
      t("settings.slack.clear.failed"),
      false,
    );
  };

  const handleReset = () => {
    setDraft(savedBaseline); setCreds(EMPTY_CREDS); setRevealed(EMPTY_REVEALED);
    setChannelInput(""); setChannelInputError(null); setBindingChannelInput("");
    setBindingError(null); setConfirmClear(false); setSaveError(null); setSaveStatus(null);
  };

  const handleGenerateLinkCode = async () => {
    if (!config || !onGenerateLinkCode) return;
    setGeneratingLinkCode(true); setLinkCodeError(null);
    await (async () => {
      try { setLinkCode(await onGenerateLinkCode(config.connectionId)); }
      catch (error) { setLinkCode(null); setLinkCodeError(errorMessageOf(error, t("settings.slack.linking.generateFailed"))); }
    })().finally(() => setGeneratingLinkCode(false));
  };
  const handleUnlinkUser = async (slackUserId: string) => {
    if (!config || !onUnlinkUser) return;
    setUnlinkingUserId(slackUserId); setUnlinkError(null);
    await (async () => {
      try { await onUnlinkUser(config.connectionId, slackUserId); }
      catch (error) { setUnlinkError(errorMessageOf(error, t("settings.slack.linking.unlinkFailed", { id: slackUserId }))); }
    })().finally(() => setUnlinkingUserId(null));
  };

  const runAction = async (kind: "ping" | "reconnect" | "disconnect") => {
    if (!config) return;
    setActionBusy(kind);
    setActionFeedback(null);
    await (async () => {
      try {
        if (kind === "ping" && onTestPing) {
          setActionFeedback(formatSlackPingFeedback(await onTestPing(config.connectionId)));
        } else if (kind === "reconnect" && onReconnect) {
          await onReconnect(config.connectionId);
          setActionFeedback({ tone: "neutral", text: t("settings.slack.action.reconnectRequested") });
        } else if (kind === "disconnect" && onDisconnect) {
          await onDisconnect(config.connectionId);
          setActionFeedback({ tone: "neutral", text: t("settings.slack.action.disconnected") });
        }
      } catch (error) {
        const fallback =
          kind === "ping"
            ? t("settings.slack.action.pingFailed")
            : kind === "reconnect"
              ? t("settings.slack.action.reconnectFailed")
              : t("settings.slack.action.disconnectFailed");
        setActionFeedback({ tone: "error", text: errorMessageOf(error, fallback) });
      }
    })().finally(() => setActionBusy(null));
  };

  const botNameById = (botId: string): string => {
    const match = availableBots?.find((bot) => bot.id === botId);
    return match ? t("settings.slack.bindings.botName", { name: match.name, id: match.id }) : botId;
  };

  const submitOnEnter = (fn: () => void) => (event: KeyboardEvent<HTMLInputElement>) => {
    if (event.key === "Enter" && !isImeComposingEvent(event)) {
      event.preventDefault();
      fn();
    }
  };

  const customCeilingOption = !isKnownRuntimeMode(draft.unlinkedRuntimeModeCeiling) ? draft.unlinkedRuntimeModeCeiling : null;
  const byobContent = (
    <>
            {showWizard ? (
              <SlackSetupWizard
                idPrefix={idPrefix} step={setupStep} connected={setupConnected && !needsSetup} config={config}
                onStep={(next) => { setSaveError(null); setSetupStep(next); }} creds={creds} revealed={revealed}
                busy={busy} saving={saving} onCred={updateCred}
                onToggleReveal={(field) => setRevealed((p) => ({ ...p, [field]: !p[field] }))}
                onSwap={swapToken} tokenMoved={tokenMoved} advancedOpen={signingSecretOpen}
                onToggleAdvanced={() => setSigningSecretOpen((o) => !o)} connectError={saveError}
                onConnect={() => void handleSetupConnect()} checks={slackSetupChecks(config)}
                canCheckAgain={config !== null && onTestPing !== undefined} checking={actionBusy === "ping"}
                checkFeedback={actionFeedback} onCheckAgain={() => void runAction("ping")} linkCode={linkCode}
                canGenerateLinkCode={onGenerateLinkCode !== undefined} generatingLinkCode={generatingLinkCode}
                linkCodeError={linkCodeError} onGenerateLinkCode={() => void handleGenerateLinkCode()} onFinish={finishSetup}
              />
            ) : null}

            {showWizard ? null : (
            <Section title={t("settings.slack.section.status")}>
              <div style={cardStyle} data-slack-status-card="">
                <div style={rowBetween}>
                  <div style={{ ...rowCenter, minWidth: 0 }}>
                    <DotMark dot={statusInfo.dot} />
                    <span data-slack-status-label="" style={text(14, INK, 600)}>{t(statusInfo.labelKey)}</span>
                    {liveStatus.teamId ? <span data-slack-team-id="" style={pillStyle("subtle")}>{t("settings.slack.status.workspace", { id: liveStatus.teamId })}</span> : null}
                    {liveStatus.botUserId ? <span data-slack-bot-user-id="" style={pillStyle("subtle")}>{t("settings.slack.status.bot", { id: liveStatus.botUserId })}</span> : null}
                    <span data-slack-status-linked-count="" style={{ ...pillStyle("subtle"), fontVariantNumeric: "tabular-nums" }}>
                      {t((linkedUsers?.length ?? 0) === 1 ? "settings.slack.linking.countOne" : "settings.slack.linking.countOther", { count: linkedUsers?.length ?? 0 })}
                    </span>
                  </div>
                  <div style={rowCenter}>
                    <span style={text(12, MUTED)}>{draft.enabled ? t("settings.slack.toggle.enabled") : t("settings.slack.toggle.disabled")}</span>
                    <Toggle on={draft.enabled} onChange={(next) => updateDraft({ enabled: next })} disabled={busy} label={t("settings.slack.toggle.aria")} />
                  </div>
                </div>

                {config ? <SlackScopeNotice report={config.scopeReport} /> : null}
                {liveStatus.lease ? (
                  <div data-slack-lease-info="" style={{ ...rowBetween, ...boxStyle(BORDER) }}>
                    <div style={{ ...colGap(2), minWidth: 0 }}>
                      <div style={{ ...text(12, INK, 500), fontFamily: MONO }}>{liveStatus.lease.leaseKey}</div>
                      <div style={{ ...text(12, MUTED), fontVariantNumeric: "tabular-nums" }}>
                        {liveStatus.lease.holderMachineId != null
                          ? t("settings.slack.lease.holder", { holder: liveStatus.lease.holderMachineId, seq: liveStatus.lease.leaseSeq })
                          : t("settings.slack.lease.holderUnassigned", { seq: liveStatus.lease.leaseSeq })}
                      </div>
                    </div>
                    <span style={pillStyle("neutral")}>{liveStatus.lease.active ? t("settings.slack.lease.active") : t("settings.slack.lease.inactive")}</span>
                  </div>
                ) : null}

                {connectionError ? (
                  <div role="alert" data-slack-connection-error="" style={{ ...rowBetween, ...boxStyle(DANGER_BORDER) }}>
                    <span style={text(12, DANGER)}><HostErrorText message={connectionError} /></span>
                    {config && onReconnect ? (
                      <Button onClick={() => void runAction("reconnect")} disabled={busy} label={t("settings.slack.action.reconnectAfterErrorAria")}>{t("settings.slack.action.reconnect")}</Button>
                    ) : null}
                  </div>
                ) : null}

                {deliveryError ? (
                  <div role="alert" data-slack-delivery-error="" style={{ ...boxStyle(BORDER_STRONG), ...text(12, WARN) }}>{deliveryError}</div>
                ) : null}

                {config ? (
                  <div style={rowCenter}>
                    <Button onClick={() => void runAction("ping")} disabled={busy || !onTestPing} label={t("settings.slack.action.testAria")}>
                      {actionBusy === "ping" ? t("settings.slack.action.testing") : t("settings.slack.action.testPing")}
                    </Button>
                    <Button onClick={() => void runAction("reconnect")} disabled={busy || !onReconnect} label={t("settings.slack.action.reconnectAria")}>
                      {actionBusy === "reconnect" ? t("settings.slack.action.reconnecting") : t("settings.slack.action.reconnect")}
                    </Button>
                    <Button
                      onClick={() => void runAction("disconnect")}
                      disabled={busy || !onDisconnect || (!config.enabled && liveStatus.status === "disabled")}
                      label={t("settings.slack.action.disconnectAria")}
                    >
                      {actionBusy === "disconnect" ? t("settings.slack.action.disconnecting") : t("settings.slack.action.disconnect")}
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

            )}

            {setupConnected && !needsSetup ? null : (
            <>
            <Section title={t("settings.slack.section.access")}>
              <div role="radiogroup" aria-label={t("settings.slack.section.access")} style={colGap(8)}>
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
                        <span style={text(13, INK, selected ? 600 : 500)}>{t(option.headingKey)}</span>
                        <span style={text(12, MUTED)}>{t(option.descriptionKey)}</span>
                      </span>
                    </button>
                  );
                })}
              </div>

              {draft.authMode === "workspace" ? (
                <div data-unlinked-ceiling-panel="" style={{ ...cardStyle, marginTop: 4 }}>
                  <div style={colGap(6)}>
                    <label htmlFor={`${idPrefix}-unlinked-ceiling`} style={text(13, INK, 500)}>{t("settings.slack.ceiling.label")}</label>
                    <div style={text(12, MUTED)}>{t("settings.slack.ceiling.description")}</div>
                    <select
                      className="goat2-select"
                      id={`${idPrefix}-unlinked-ceiling`}
                      aria-label={t("settings.slack.ceiling.label")}
                      disabled={busy}
                      value={draft.unlinkedRuntimeModeCeiling}
                      onChange={(e) => updateDraft({ unlinkedRuntimeModeCeiling: e.target.value })}
                      style={{ ...inputStyle(busy), paddingRight: 28, cursor: busy ? "default" : "pointer" }}
                    >
                      {UNLINKED_MODE_OPTIONS.map((opt) => <option key={opt.value} value={opt.value}>{t(opt.labelKey)}</option>)}
                      {customCeilingOption ? <option value={customCeilingOption}>{customCeilingOption}</option> : null}
                    </select>
                  </div>
                  <div role="note" style={{ ...boxStyle(BORDER_STRONG), ...text(12, draft.unlinkedRuntimeModeCeiling === "full-access" ? WARN : MUTED) }}>
                    {draft.unlinkedRuntimeModeCeiling === "full-access"
                      ? t("settings.slack.ceiling.fullAccessCaution")
                      : t("settings.slack.ceiling.caution")}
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

            {showWizard ? null : (
            <Section title={t("settings.slack.section.credentials")}>
              <div style={text(12, MUTED)}>
                {t("settings.slack.credentials.intro")}
              </div>
              <div style={cardStyle}>
                <CredentialField
                  id={`${idPrefix}-app-token`} fieldKey="appToken" label={t("settings.slack.credentials.appToken.label")}
                  description={t("settings.slack.credentials.appToken.description")}
                  stored={config?.hasAppToken === true} placeholder="xapp-..." value={creds.appToken}
                  revealed={revealed.appToken} disabled={busy}
                  onChange={(v) => updateCred("appToken", v)} onToggleReveal={() => setRevealed((p) => ({ ...p, appToken: !p.appToken }))}
                />
                <TokenCheckNotice field="appToken" value={creds.appToken} disabled={busy} onSwap={() => swapToken("appToken")} />
                <CredentialField
                  id={`${idPrefix}-bot-token`} fieldKey="botToken" label={t("settings.slack.credentials.botToken.label")}
                  description={t("settings.slack.credentials.botToken.description")}
                  stored={config?.hasBotToken === true} placeholder="xoxb-..." value={creds.botToken}
                  revealed={revealed.botToken} disabled={busy}
                  onChange={(v) => updateCred("botToken", v)} onToggleReveal={() => setRevealed((p) => ({ ...p, botToken: !p.botToken }))}
                />
                <TokenCheckNotice field="botToken" value={creds.botToken} disabled={busy} onSwap={() => swapToken("botToken")} />
                {tokenMoved ? <div role="status" data-slack-token-moved="" style={text(12, MUTED)}>{tokenMoved}</div> : null}
                <div style={{ borderTop: `1px solid ${LINE}`, paddingTop: 10, ...colGap(10) }}>
                  <div style={rowBetween}>
                    <button type="button" aria-expanded={signingSecretOpen} onClick={() => setSigningSecretOpen((o) => !o)} style={disclosureBtnStyle}>
                      <Chevron open={signingSecretOpen} />
                      <span>{t("settings.slack.credentials.signingSecret.toggle")}</span>
                    </button>
                    {config?.hasSigningSecret ? (
                      <span data-credential-stored="signingSecret" style={pillStyle("neutral")}>{t("settings.slack.credential.stored")}</span>
                    ) : (
                      <span style={text(12, FAINT)}>{t("settings.slack.credentials.signingSecret.hint")}</span>
                    )}
                  </div>
                  {signingSecretOpen ? (
                    <CredentialField
                      id={`${idPrefix}-signing-secret`} fieldKey="signingSecret" label={t("settings.slack.credentials.signingSecret.label")}
                      description={t("settings.slack.credentials.signingSecret.description")}
                      stored={config?.hasSigningSecret === true} placeholder={t("settings.slack.credentials.signingSecret.placeholder")} value={creds.signingSecret}
                      revealed={revealed.signingSecret} disabled={busy}
                      onChange={(v) => updateCred("signingSecret", v)} onToggleReveal={() => setRevealed((p) => ({ ...p, signingSecret: !p.signingSecret }))}
                    />
                  ) : null}
                </div>

                {hasStoredCredentials ? (
                  <div style={{ borderTop: `1px solid ${LINE}`, paddingTop: 12, ...colGap(8) }}>
                    {confirmClear ? (
                      <div data-clear-credentials-confirm="" style={{ ...rowBetween, ...boxStyle(DANGER_BORDER) }}>
                        <span style={text(12, INK)}>{t("settings.slack.clear.confirmPrompt")}</span>
                        <div style={rowCenter}>
                          <Button onClick={() => setConfirmClear(false)} disabled={busy} label={t("settings.slack.clear.cancelAria")}>{t("settings.slack.clear.cancel")}</Button>
                          <Button onClick={() => void handleConfirmClearCredentials()} disabled={busy} label={t("settings.slack.clear.confirmAria")}>{t("settings.slack.clear.confirm")}</Button>
                        </div>
                      </div>
                    ) : (
                      <div style={rowBetween}>
                        <span style={text(12, MUTED)}>{t("settings.slack.clear.description")}</span>
                        <Button danger onClick={() => setConfirmClear(true)} disabled={busy} label={t("settings.slack.clear.button")}>{t("settings.slack.clear.button")}</Button>
                      </div>
                    )}
                  </div>
                ) : null}
              </div>
            </Section>
            )}

            <Section title={t("settings.slack.section.channels")}>
              <div style={cardStyle}>
                <div style={colGap(8)}>
                  <div style={text(13, INK, 500)}>{t("settings.slack.scope.title")}</div>
                  <div style={text(12, MUTED)}>{t("settings.slack.scope.description")}</div>
                  <div role="radiogroup" aria-label={t("settings.slack.scope.aria")} style={rowCenter}>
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
                          {t(option.labelKey)}
                        </button>
                      );
                    })}
                  </div>
                </div>

                {channelList.enabled ? (
                  <div data-slack-channel-list={channelList.loading ? "loading" : channelList.failed ? "failed" : "listed"} style={rowBetween}>
                    <span role="status" style={text(12, channelList.failed ? WARN : MUTED)}>
                      {channelList.loading ? t("settings.slack.channelList.loading") : channelList.failed ? t("settings.slack.channelList.failed") : null}
                    </span>
                    <Button onClick={channelList.refresh} disabled={busy || channelList.loading} label={t("settings.slack.channelList.refresh")}>
                      {t("settings.slack.channelList.refresh")}
                    </Button>
                  </div>
                ) : null}

                {draft.channelScope === "listed" ? (
                  <div data-channel-allowlist="" style={{ borderTop: `1px solid ${LINE}`, paddingTop: 12, ...colGap(10) }}>
                    <label htmlFor={`${idPrefix}-allow-channel`} style={text(13, INK, 500)}>{t("settings.slack.allowlist.label")}</label>
                    {channelOptions && channelOptions.length > 0 ? (
                      <>
                        <SlackChannelPicker
                          kind="allowlist" channels={channelOptions} excludeIds={draft.allowedChannelIds} disabled={busy}
                          onPick={(channelId) => {
                            setChannelInputError(null);
                            if (!draft.allowedChannelIds.includes(channelId)) updateDraft({ allowedChannelIds: [...draft.allowedChannelIds, channelId] });
                          }}
                        />
                        <div style={text(12, MUTED)}>{t("settings.slack.channelPicker.manualLabel")}</div>
                      </>
                    ) : null}
                    <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                      <input
                        id={`${idPrefix}-allow-channel`} type="text" aria-label={t("settings.slack.allowlist.inputAria")}
                        placeholder="C0123456789" disabled={busy} value={channelInput}
                        onChange={(e) => { setChannelInputError(null); setChannelInput(e.target.value); }}
                        onKeyDown={submitOnEnter(addAllowedChannels)}
                        style={{ ...inputStyle(busy), flex: "1 1 0%", fontFamily: MONO }}
                      />
                      <Button onClick={addAllowedChannels} disabled={busy} label={t("settings.slack.allowlist.addAria")}>{t("settings.slack.allowlist.add")}</Button>
                    </div>
                    <ErrorLine error={channelInputError} />
                    {draft.allowedChannelIds.length > 0 ? (
                      <ul aria-label={t("settings.slack.allowlist.listAria")} style={{ listStyle: "none", margin: 0, padding: 0, display: "flex", flexWrap: "wrap", gap: 6 }}>
                        {draft.allowedChannelIds.map((channelId) => (
                          <li key={channelId} style={{ display: "inline-flex", alignItems: "center", gap: 6, padding: "3px 8px", borderRadius: 6, border: `1px solid ${BORDER_STRONG}`, backgroundColor: SURFACE }}>
                            {slackChannelLabel(channelOptions, channelId) ? <span style={text(12, INK, 500)}>{slackChannelLabel(channelOptions, channelId)}</span> : null}
                            <span style={{ ...text(12, INK, 500), fontFamily: MONO }}>{channelId}</span>
                            <button
                              type="button" disabled={busy} aria-label={t("settings.slack.allowlist.removeAria", { id: channelId })}
                              onClick={() => updateDraft({ allowedChannelIds: draft.allowedChannelIds.filter((c) => c !== channelId) })}
                              style={{ all: "unset", cursor: busy ? "default" : "pointer", ...text(12, MUTED, 600), paddingInline: 2 }}
                            >
                              ×
                            </button>
                          </li>
                        ))}
                      </ul>
                    ) : (
                      <div style={text(12, FAINT)}>{t("settings.slack.allowlist.empty")}</div>
                    )}
                  </div>
                ) : null}

                <div style={{ borderTop: `1px solid ${LINE}`, paddingTop: 12, ...colGap(10) }}>
                  <div style={rowBetween}>
                    <button type="button" aria-expanded={bindingsOpen} onClick={() => setBindingsOpen((o) => !o)} style={disclosureBtnStyle}>
                      <Chevron open={bindingsOpen} />
                      <span>{t("settings.slack.bindings.title")}</span>
                    </button>
                    <span data-binding-count="" style={{ ...pillStyle("subtle"), fontVariantNumeric: "tabular-nums" }}>
                      {draft.botBindings.length} / {SLACK_BOT_BINDING_LIMIT}
                    </span>
                  </div>
                  {!bindingsOpen ? (
                    <div style={text(12, MUTED)}>{t("settings.slack.bindings.collapsedHint")}</div>
                  ) : (
                    <div data-bot-bindings-panel="" style={colGap(10)}>
                      <div style={text(12, MUTED)}>{t("settings.slack.bindings.description")}</div>
                      {channelOptions && channelOptions.length > 0 && draft.botBindings.length < SLACK_BOT_BINDING_LIMIT ? (
                        <SlackChannelPicker
                          kind="binding" channels={channelOptions} excludeIds={draft.botBindings.map((b) => b.channelId)} disabled={busy}
                          onPick={(channelId) => { setBindingError(null); setBindingChannelInput(channelId); }}
                        />
                      ) : null}
                      <div style={rowCenter}>
                        <input
                          type="text" aria-label={t("settings.slack.bindings.channelAria")} placeholder="C0123456789"
                          disabled={busy || draft.botBindings.length >= SLACK_BOT_BINDING_LIMIT}
                          value={bindingChannelInput}
                          onChange={(e) => { setBindingError(null); setBindingChannelInput(e.target.value); }}
                          onKeyDown={submitOnEnter(addBotBinding)}
                          style={{ ...inputStyle(busy), flex: "1 1 160px", fontFamily: MONO }}
                        />
                        {availableBots && availableBots.length > 0 ? (
                          <select
                            className="goat2-select"
                            aria-label={t("settings.slack.bindings.botAria")}
                            disabled={busy || draft.botBindings.length >= SLACK_BOT_BINDING_LIMIT}
                            value={bindingBotInput || availableBots[0]?.id || ""}
                            onChange={(e) => { setBindingError(null); setBindingBotInput(e.target.value); }}
                            style={{ ...inputStyle(busy), paddingRight: 28, cursor: busy ? "default" : "pointer", flex: "1 1 180px" }}
                          >
                            {availableBots.map((bot) => <option key={bot.id} value={bot.id}>{bot.name}</option>)}
                          </select>
                        ) : (
                          <input
                            type="text" aria-label={t("settings.slack.bindings.botIdAria")} placeholder="bot-id"
                            disabled={busy || draft.botBindings.length >= SLACK_BOT_BINDING_LIMIT}
                            value={bindingBotInput}
                            onChange={(e) => { setBindingError(null); setBindingBotInput(e.target.value); }}
                            onKeyDown={submitOnEnter(addBotBinding)}
                            style={{ ...inputStyle(busy), flex: "1 1 180px", fontFamily: MONO }}
                          />
                        )}
                        <Button onClick={addBotBinding} disabled={busy || draft.botBindings.length >= SLACK_BOT_BINDING_LIMIT} label={t("settings.slack.bindings.addAria")}>
                          {t("settings.slack.bindings.add")}
                        </Button>
                      </div>
                      <ErrorLine error={bindingError} />
                      {draft.botBindings.length > 0 ? (
                        <div role="list" aria-label={t("settings.slack.bindings.listAria")} style={{ border: `1px solid ${BORDER}`, borderRadius: 8, backgroundColor: SURFACE, overflow: "hidden" }}>
                          {draft.botBindings.map((binding, index) => (
                            <div key={binding.channelId} role="listitem" style={{ ...rowBetween, padding: "8px 12px", borderBottom: index < draft.botBindings.length - 1 ? `1px solid ${LINE}` : undefined }}>
                              <div style={{ ...rowCenter, minWidth: 0 }}>
                                {slackChannelLabel(channelOptions, binding.channelId) ? <span style={text(12, INK, 500)}>{slackChannelLabel(channelOptions, binding.channelId)}</span> : null}
                                <span style={{ ...text(12, INK, 500), fontFamily: MONO }}>{binding.channelId}</span>
                                <span style={text(12, FAINT)}>→</span>
                                <span style={text(12, MUTED)}>{botNameById(binding.botId)}</span>
                              </div>
                              <Button
                                onClick={() => { setBindingError(null); updateDraft({ botBindings: draft.botBindings.filter((b) => b.channelId !== binding.channelId) }); }}
                                disabled={busy} label={t("settings.slack.bindings.removeAria", { id: binding.channelId })}
                              >
                                {t("settings.slack.bindings.remove")}
                              </Button>
                            </div>
                          ))}
                        </div>
                      ) : (
                        <div style={text(12, FAINT)}>{t("settings.slack.bindings.empty")}</div>
                      )}
                    </div>
                  )}
                </div>
              </div>
            </Section>

            {showWizard ? null : (
              <div data-slack-setup-manifest="" style={{ ...cardStyle, marginBottom: 14 }}>
                <div style={rowBetween}>
                  <button
                    type="button" aria-expanded={setupManifestOpen} data-slack-setup-manifest-disclosure=""
                    onClick={() => setSetupManifestOpen((o) => !o)} style={disclosureBtnStyle}
                  >
                    <Chevron open={setupManifestOpen} />
                    <span>{t("settings.slack.setupManifest.title")}</span>
                  </button>
                  {setupManifestOpen ? null : <span style={text(12, MUTED)}>{t("settings.slack.setupManifest.hint")}</span>}
                </div>
                {setupManifestOpen ? (
                  <div data-slack-setup-manifest-panel="" style={colGap(10)}>
                    <div data-slack-agent-view-note="" role="note" style={{ ...boxStyle(BORDER_STRONG), ...text(12, INK) }}>
                      {t("settings.slack.setupManifest.agentViewNote")}
                    </div>
                    <SlackManifestPanel idPrefix={idPrefix + "-configured"} toolOptIns={addingNewByob ? undefined : manifestWorkspace?.slackToolOptIns ?? config?.toolOptIns} />
                  </div>
                ) : null}
              </div>
            )}

            {showWizard || config === null || !showLegacyTools ? null : (
              <SlackToolOptInsPanel
                key={JSON.stringify([config.connectionId, config.teamId, config.toolOptIns, config.hasUserToken])} config={config} channels={channelOptions}
                idPrefix={idPrefix} onSaveToolOptIns={onSaveToolOptIns} onSaveUserToken={onSaveUserToken}
              />
            )}

            {showWizard ? null : (
            <Section title={t("settings.slack.section.save")} last>
              <div data-slack-save-bar="" style={rowBetween}>
                <div style={{ ...colGap(4), minWidth: 0 }}>
                  {saveError ? (
                    <ErrorLine error={saveError} />
                  ) : saveStatus ? (
                    <div role="status" data-slack-save-status="" style={text(12, MUTED)}>{saveStatus}</div>
                  ) : (
                    <div style={text(12, isDirty ? INK : MUTED)}>{isDirty ? t("settings.slack.save.unsaved") : t("settings.slack.save.allSaved")}</div>
                  )}
                </div>
                <div style={rowCenter}>
                  <Button onClick={handleReset} disabled={busy || !isDirty} label={t("settings.slack.save.resetAria")}>{t("settings.slack.save.reset")}</Button>
                  <Button primary onClick={() => void handleSave()} disabled={busy || (!isDirty && config !== null)} label={t("settings.slack.save.saveAria")}>
                    {saving ? t("settings.slack.save.saving") : t("settings.slack.save.save")}
                  </Button>
                </div>
              </div>
            </Section>
            )}
            </>
            )}
    </>
  );

  return (
    <div data-settings-page="slack" data-channel-settings-surface="" style={{ backgroundColor: "var(--surface-well, var(--goat2-canvas, #FFFFFF))", display: "flex", flex: "1 1 0%", justifyContent: "center", minWidth: 0, overflow: "auto" }}>
      <style>{SCOPED_STYLES}</style>
      <div style={{ boxSizing: "border-box", width: "100%", maxWidth: 720, padding: "28px 32px 48px", ...colGap(0) }}>
        <header style={{ ...colGap(4), marginBottom: 18 }}>
          <h1 style={{ ...text(20, INK, 600), alignItems: "center", display: "flex", gap: 10, margin: 0, textWrap: "balance" }}>
            <SlackLogo size={22} />
            <span>Slack</span>
          </h1>
          <p style={{ ...text(13, MUTED), margin: 0, maxWidth: "65ch" }}>{t("settings.slack.description")}</p>
        </header>

        {botChannelPort ? (
          <SlackWorkspacesPanel
            port={botChannelPort}
            toolsPort={workspaceToolsPort}
            workspaces={workspaces ?? []}
            availableBots={availableBots}
            onUpsertWorkspace={onUpsertWorkspace ?? (() => {})}
            onRemoveWorkspace={onRemoveWorkspace ?? (() => {})}
            onReloadWorkspaces={onReloadWorkspaces ?? (() => {})}
          />
        ) : null}

        {loading && config === null && !botChannelPort ? (
          <SlackLoadingSkeleton />
        ) : loadError && config === null && !botChannelPort ? (
          <section role="alert" aria-label={t("settings.slack.loadError.aria")} data-slack-load-error="" style={{ ...cardStyle, borderColor: DANGER_BORDER, backgroundColor: SURFACE }}>
            <div style={text(14, INK, 600)}>{t("settings.slack.loadError.title")}</div>
            <p style={{ ...text(13, MUTED), margin: 0 }}><HostErrorText message={loadError} /></p>
            {onRetryLoad ? <div><Button onClick={onRetryLoad} label={t("settings.slack.loadError.retryAria")}>{t("settings.slack.loadError.retry")}</Button></div> : null}
          </section>
        ) : botChannelPort ? (
          <ChannelDisclosure
            title={t("settings.channels.slack.byobTitle")}
            hint={t("settings.channels.slack.byobHint")}
            open={byobOpen}
            onToggle={() => setByobOpen((o) => !o)}
            dataAttr="slack-byob"
          >
            <ChannelByobConnectionsList
              platform="slack"
              connections={slackByobConnections}
              selectedConnectionId={addingNewByob ? null : (editingByobId ?? config?.connectionId ?? slackByobConnections[0]?.connectionId ?? null)}
              disabled={busy}
              onSelectEdit={(connectionId) => {
                setAddingNewByob(false);
                setEditingByobId(connectionId);
                const picked = slackByobConnections.find((w) => w.connectionId === connectionId);
                if (picked) {
                  setDraft({
                    enabled: picked.enabled,
                    authMode: picked.authMode === "workspace" ? "workspace" : "linked",
                    unlinkedRuntimeModeCeiling: picked.unlinkedRuntimeModeCeiling,
                    channelScope: picked.channelScope === "listed" ? "listed" : "all",
                    allowedChannelIds: [...picked.allowedScopeIds],
                    botBindings: picked.botBindings.map((b) => ({ channelId: b.scopeId, botId: b.botId })),
                  });
                } else {
                  setDraft(savedBaseline);
                }
                setCreds(EMPTY_CREDS);
                setRevealed(EMPTY_REVEALED);
                setSaveError(null);
                setSaveStatus(null);
              }}
              onAddAnother={() => {
                setAddingNewByob(true);
                setEditingByobId(null);
                setDraft(baselineFromConfig(null));
                setCreds(EMPTY_CREDS);
                setRevealed(EMPTY_REVEALED);
                setSaveError(null);
                setSaveStatus(null);
              }}
              onRemove={async (connectionId) => {
                await botChannelPort.removeConnection("slack", connectionId);
                onRemoveWorkspace?.(connectionId);
                if (addingNewByob) setAddingNewByob(false);
                if (editingByobId === connectionId) setEditingByobId(null);
                setSaveStatus(t("settings.channels.actions.removed"));
              }}
            />
            {slackByobConnections.length > 0 ? (
              <div data-slack-byob-mode={addingNewByob ? "add" : "edit"} style={rowBetween}>
                <span style={text(12, INK, 500)}>
                  {addingNewByob
                    ? t("settings.channels.byob.addingBanner")
                    : t("settings.channels.byob.editingBanner", {
                        name: activeSlackByob?.displayName || activeSlackByob?.connectionId || config?.connectionId || slackByobConnections[0]?.displayName || slackByobConnections[0]?.connectionId || "Slack",
                      })}
                </span>
                {!addingNewByob ? (
                  <Button
                    disabled={busy}
                    onClick={() => {
                      setAddingNewByob(true);
                      setEditingByobId(null);
                      setDraft(baselineFromConfig(null));
                      setCreds(EMPTY_CREDS);
                      setRevealed(EMPTY_REVEALED);
                      setSaveError(null);
                      setSaveStatus(null);
                    }}
                    label={t("settings.channels.byob.addAnother")}
                  >
                    {t("settings.channels.byob.addAnother")}
                  </Button>
                ) : null}
              </div>
            ) : null}
            {byobContent}
          </ChannelDisclosure>
        ) : (
          byobContent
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
