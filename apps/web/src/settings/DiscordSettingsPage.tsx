// Settings > Channels > Discord: 1-Click OAuth2 onboarding, connected servers list,
// honest zero-egress attachment capability note, and progressive BYOB Bot Token setup.
import { useId, useState, type ReactNode } from "react";
import type { ChannelConnectionConfig } from "@goat2/client/bot-channels";
import type { ChannelOAuthStartResult } from "@goat2/contracts-rs";
import { DiscordLogo } from "../bot-home/BotChromeChips.tsx";
import { useWebT } from "../i18n/index.ts";
import { HostErrorText } from "../i18n/HostErrorText";
import { Button, ErrorLine, FAINT, INK, LINE, MUTED, text } from "../providers/ui.tsx";
import { resolveWebOAuthCallbackOrigin, type BotChannelHostPort } from "./botChannelHostAdapter.ts";
import {
  CHANNEL_PAGE_SCOPED_STYLES,
  ChannelByobConnectionsList,
  ChannelCapabilityNote,
  ChannelConnectionCard,
  ChannelDisclosure,
  ChannelLoadingSkeleton,
  ChannelNotice,
  ChannelOAuthPendingBanner,
  ChannelPrimaryButton,
  openSafeChannelUrl,
} from "./ChannelCommonParts.tsx";
import { CARD_STYLE, SECONDARY_BUTTON } from "./projects/styles.tsx";
import { copySlackText } from "./slackManifest.ts";
import type { SlackBotOption } from "./slackSettingsModel.ts";
import {
  DANGER_BORDER,
  MONO,
  SURFACE,
  boxStyle,
  colGap,
  inputStyle,
  rowBetween,
  rowCenter,
} from "./slackSettingsStyles.ts";

/** Least-privilege Discord bot permissions: View Channels, Send Messages, Send in Threads, Read History, Attach Files. */
const DISCORD_MIN_PERMISSIONS = "274878008320";

export function buildDiscordInviteUrl(rawApplicationId: string): string | null {
  const appId = rawApplicationId.trim();
  if (!/^\d{17,22}$/.test(appId)) return null;
  return `https://discord.com/oauth2/authorize?client_id=${encodeURIComponent(appId)}&permissions=${DISCORD_MIN_PERMISSIONS}&scope=bot%20applications.commands`;
}

export interface DiscordSettingsPageProps {
  readonly port: BotChannelHostPort;
  readonly connections: readonly ChannelConnectionConfig[];
  readonly loading?: boolean | undefined;
  readonly loadError?: string | null | undefined;
  readonly availableBots?: readonly SlackBotOption[] | undefined;
  readonly onUpsertConnection: (connection: ChannelConnectionConfig) => void;
  readonly onRemoveConnection: (connectionId: string) => void;
  readonly onRetryLoad?: (() => void) | undefined;
}

export function DiscordSettingsPage({
  port,
  connections,
  loading = false,
  loadError = null,
  availableBots,
  onUpsertConnection,
  onRemoveConnection,
  onRetryLoad,
}: DiscordSettingsPageProps): ReactNode {
  const t = useWebT();
  const idPrefix = useId();
  const byobConnections = connections.filter((c) => c.mode === "byob");
  const [editingByobId, setEditingByobId] = useState<string | null>(
    () => byobConnections[0]?.connectionId ?? null,
  );
  const byobConnection =
    editingByobId !== null
      ? byobConnections.find((c) => c.connectionId === editingByobId) ?? null
      : null;

  const [startingOAuth, setStartingOAuth] = useState(false);
  const [pendingOAuth, setPendingOAuth] = useState<ChannelOAuthStartResult | null>(null);
  const [completingOAuth, setCompletingOAuth] = useState(false);
  const [oauthError, setOauthError] = useState<string | null>(null);
  const [pageStatus, setPageStatus] = useState<string | null>(null);

  const [byobOpen, setByobOpen] = useState<boolean>(() => byobConnections.length > 0);
  const [botToken, setBotToken] = useState("");
  const [revealToken, setRevealToken] = useState(false);
  const [applicationId, setApplicationId] = useState("");
  const [inviteCopied, setInviteCopied] = useState(false);
  const [savingByob, setSavingByob] = useState(false);
  const [byobError, setByobError] = useState<string | null>(null);
  const [byobFeedback, setByobFeedback] = useState<string | null>(null);
  const [confirmClearByob, setConfirmClearByob] = useState(false);

  const inviteUrl = buildDiscordInviteUrl(applicationId);

  const startOAuth = async (connectionId?: string) => {
    setStartingOAuth(true);
    setOauthError(null);
    setPageStatus(null);
    try {
      const callbackOrigin = resolveWebOAuthCallbackOrigin();
      const result = await port.startOAuth({
        platform: "discord",
        ...(connectionId ? { connectionId } : {}),
        ...(callbackOrigin ? { callbackOrigin } : {}),
        clientSurface: "web",
      });
      setPendingOAuth(result);
      openSafeChannelUrl(result.authorizeUrl);
    } catch (error: unknown) {
      setOauthError(error instanceof Error && error.message ? error.message : t("settings.channels.oauth.startFailed"));
    }
    setStartingOAuth(false);
  };

  const reconcileOAuth = async () => {
    try {
      const latest = await port.listConnections("discord");
      const beforeIds = new Set(connections.map((c) => c.connectionId));
      const added = latest.find((c) => !beforeIds.has(c.connectionId));
      for (const conn of latest) onUpsertConnection(conn);
      if (added) {
        setPendingOAuth(null);
        setPageStatus(t("settings.channels.oauth.completed"));
      }
    } catch {
      // Focus reconciliation is best-effort; manual handoff stays open.
    }
  };

  const completeHandoff = async (handoffCode: string) => {
    if (!pendingOAuth) return;
    setCompletingOAuth(true);
    setOauthError(null);
    try {
      const snapshot = await port.completeOAuth({
        platform: "discord",
        state: pendingOAuth.state,
        handoffCode,
      });
      onUpsertConnection(snapshot.connection);
      setPendingOAuth(null);
      setPageStatus(t("settings.channels.oauth.completed"));
    } catch (error: unknown) {
      setOauthError(error instanceof Error && error.message ? error.message : t("settings.channels.oauth.completeFailed"));
    }
    setCompletingOAuth(false);
  };

  const saveByob = async () => {
    const trimmed = botToken.trim();
    if (!trimmed && !byobConnection?.hasBotToken) {
      setByobError(t("settings.channels.credentials.tokenRequired"));
      return;
    }
    setSavingByob(true);
    setByobError(null);
    setByobFeedback(null);
    try {
      const snapshot = await port.configureByob({
        platform: "discord",
        ...(byobConnection ? { connectionId: byobConnection.connectionId } : {}),
        enabled: true,
        credentials: {
          ...(trimmed ? { botToken: trimmed } : {}),
          clearCredentials: false,
        },
      });
      onUpsertConnection(snapshot.connection);
      setEditingByobId(snapshot.connection.connectionId);
      setBotToken("");
      setRevealToken(false);
      setByobFeedback(t("settings.channels.credentials.saved"));
    } catch (error: unknown) {
      setByobError(error instanceof Error && error.message ? error.message : t("settings.channels.credentials.saveFailed"));
    }
    setSavingByob(false);
  };

  const clearByob = async () => {
    if (!byobConnection) return;
    setSavingByob(true);
    setByobError(null);
    setByobFeedback(null);
    try {
      const snapshot = await port.configureByob({
        platform: "discord",
        connectionId: byobConnection.connectionId,
        enabled: false,
        credentials: { clearCredentials: true },
      });
      onUpsertConnection(snapshot.connection);
      setConfirmClearByob(false);
      setByobFeedback(t("settings.channels.credentials.cleared"));
    } catch (error: unknown) {
      setByobError(error instanceof Error && error.message ? error.message : t("settings.channels.actions.failed"));
    }
    setSavingByob(false);
  };

  const copyInviteUrl = async () => {
    if (!inviteUrl) return;
    if (await copySlackText(inviteUrl)) setInviteCopied(true);
  };

  const hasUnsavedDraft = botToken.trim().length > 0;

  return (
    <div
      data-settings-page="discord"
      data-channel-settings-surface=""
      data-settings-unsaved-draft={hasUnsavedDraft ? "true" : undefined}
      style={{
        display: "flex",
        flex: "1 1 0%",
        justifyContent: "center",
        minWidth: 0,
        overflow: "auto",
      }}
    >
      <style>{CHANNEL_PAGE_SCOPED_STYLES}</style>
      <div style={{ boxSizing: "border-box", width: "100%", maxWidth: 720, padding: "28px 32px 48px", ...colGap(18) }}>
        <header style={colGap(4)}>
          <h1 style={{ ...text(20, INK, 600), alignItems: "center", display: "flex", gap: 10, margin: 0 }}>
            <DiscordLogo size={22} />
            <span>{t("common.channelsPlatformDiscord")}</span>
          </h1>
          <p style={{ ...text(13, MUTED), margin: 0 }}>{t("settings.channels.discord.subtitle")}</p>
          <p data-discord-agent-tools="" style={{ ...text(12, MUTED), margin: 0 }}>{t("settings.channels.discord.agentTools")}</p>
        </header>

        {loading && connections.length === 0 ? (
          <ChannelLoadingSkeleton />
        ) : loadError && connections.length === 0 ? (
          <section role="alert" data-discord-load-error="" style={{ ...CARD_STYLE, border: `1px solid ${DANGER_BORDER}` }}>
            <div style={text(14, INK, 600)}>{t("settings.channels.loadError.title")}</div>
            <p style={{ ...text(13, MUTED), margin: 0 }}><HostErrorText message={loadError} /></p>
            {onRetryLoad ? (
              <div>
                <button type="button" onClick={onRetryLoad} style={SECONDARY_BUTTON}>
                  {t("settings.channels.retry")}
                </button>
              </div>
            ) : null}
          </section>
        ) : (
          <>
            <section data-discord-oauth-card="" style={CARD_STYLE}>
              <div style={rowBetween}>
                <div style={{ ...colGap(4), flex: "1 1 280px", minWidth: 0 }}>
                  <h2 style={{ ...text(14, INK, 600), margin: 0 }}>{t("settings.channels.discord.connectTitle")}</h2>
                  <p style={{ ...text(12, MUTED), margin: 0 }}>{t("settings.channels.discord.connectDescription")}</p>
                </div>
                <ChannelPrimaryButton
                  disabled={startingOAuth || completingOAuth}
                  onClick={() => void startOAuth()}
                  dataAttr={{ "data-discord-connect-oauth": "" }}
                >
                  {startingOAuth
                    ? t("settings.channels.discord.connectingCta")
                    : connections.length > 0
                      ? t("settings.channels.discord.addAnotherCta")
                      : t("settings.channels.discord.connectCta")}
                </ChannelPrimaryButton>
              </div>

              {connections.length === 0 ? (
                <ChannelCapabilityNote platform="discord" capability={{ inboundDirect: true, outboundDirect: false }} />
              ) : null}

              {pendingOAuth ? (
                <ChannelOAuthPendingBanner
                  platform="discord"
                  pending={pendingOAuth}
                  submitting={completingOAuth}
                  error={oauthError}
                  onReconcile={reconcileOAuth}
                  onCompleteHandoff={completeHandoff}
                  onCancel={() => {
                    setPendingOAuth(null);
                    setOauthError(null);
                  }}
                />
              ) : (
                <ErrorLine error={oauthError} />
              )}

              {pageStatus ? <ChannelNotice tone="muted">{pageStatus}</ChannelNotice> : null}
            </section>

            <section aria-labelledby="discord-servers-heading" data-discord-servers-list="" style={colGap(10)}>
              <h2 id="discord-servers-heading" style={{ ...text(13, INK, 600), margin: 0 }}>
                {t("settings.channels.discord.serversHeading")}
              </h2>
              {connections.length === 0 ? (
                <div data-discord-servers-empty="" style={text(12, FAINT)}>
                  {t("settings.channels.discord.serversEmpty")}
                </div>
              ) : (
                <div style={colGap(12)}>
                  {connections.map((conn) => (
                    <ChannelConnectionCard
                      key={conn.connectionId}
                      connection={conn}
                      port={port}
                      availableBots={availableBots}
                      onUpdated={onUpsertConnection}
                      onRemoved={(connectionId, warning) => {
                        onRemoveConnection(connectionId);
                        setPageStatus(warning || t("settings.channels.actions.removed"));
                      }}
                      onReauthorize={(connectionId) => void startOAuth(connectionId)}
                    />
                  ))}
                </div>
              )}
            </section>

            <ChannelDisclosure
              title={t("settings.channels.discord.byobTitle")}
              hint={t("settings.channels.discord.byobHint")}
              open={byobOpen}
              onToggle={() => setByobOpen((o) => !o)}
              dataAttr="discord-byob"
            >
              <p style={{ ...text(12, MUTED), margin: 0 }}>{t("settings.channels.discord.byobDescription")}</p>

              <ChannelByobConnectionsList
                platform="discord"
                connections={byobConnections}
                selectedConnectionId={byobConnection?.connectionId ?? null}
                disabled={savingByob}
                onSelectEdit={(connectionId) => {
                  setEditingByobId(connectionId);
                  setBotToken("");
                  setRevealToken(false);
                  setByobError(null);
                  setByobFeedback(null);
                  setConfirmClearByob(false);
                }}
                onAddAnother={() => {
                  setEditingByobId(null);
                  setBotToken("");
                  setRevealToken(false);
                  setApplicationId("");
                  setByobError(null);
                  setByobFeedback(null);
                  setConfirmClearByob(false);
                }}
                onRemove={async (connectionId) => {
                  const res = await port.removeConnection("discord", connectionId);
                  onRemoveConnection(connectionId);
                  if (editingByobId === connectionId) setEditingByobId(null);
                  setByobFeedback(res.remoteRevokeWarning || t("settings.channels.actions.removed"));
                }}
              />

              {byobConnections.length > 0 ? (
                <div data-discord-byob-mode={byobConnection ? "edit" : "add"} style={rowBetween}>
                  <span style={text(12, INK, 500)}>
                    {byobConnection
                      ? t("settings.channels.byob.editingBanner", {
                          name: byobConnection.displayName || byobConnection.botHandle || byobConnection.connectionId,
                        })
                      : t("settings.channels.byob.addingBanner")}
                  </span>
                  {byobConnection ? (
                    <button
                      type="button"
                      disabled={savingByob}
                      onClick={() => {
                        setEditingByobId(null);
                        setBotToken("");
                        setRevealToken(false);
                        setConfirmClearByob(false);
                      }}
                      style={SECONDARY_BUTTON}
                    >
                      {t("settings.channels.byob.cancelEdit")}
                    </button>
                  ) : null}
                </div>
              ) : null}

              <div style={colGap(6)}>
                <div style={rowBetween}>
                  <label htmlFor={`${idPrefix}-discord-bot-token`} style={text(13, INK, 500)}>
                    {t("settings.channels.discord.botTokenLabel")}
                  </label>
                  {byobConnection?.hasBotToken ? (
                    <span data-discord-byob-stored="" style={{ ...text(12, MUTED, 500) }}>
                      {t("settings.channels.credentials.stored")}
                    </span>
                  ) : null}
                </div>
                <div style={text(12, MUTED)}>{t("settings.channels.discord.botTokenDescription")}</div>
                <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                  <input
                    id={`${idPrefix}-discord-bot-token`}
                    data-discord-byob-token=""
                    type={botToken.length > 0 && revealToken ? "text" : "password"}
                    autoComplete="off"
                    spellCheck={false}
                    disabled={savingByob}
                    value={botToken}
                    placeholder={
                      byobConnection?.hasBotToken
                        ? t("settings.channels.credentials.storedPlaceholder")
                        : t("settings.channels.discord.botTokenPlaceholder")
                    }
                    onChange={(e) => {
                      setByobError(null);
                      setByobTokenSafe(e.target.value, setBotToken, setRevealToken);
                    }}
                    style={{ ...inputStyle(savingByob), flex: "1 1 0%", fontFamily: MONO }}
                  />
                  {botToken.length > 0 ? (
                    <button
                      type="button"
                      disabled={savingByob}
                      onClick={() => setRevealToken((r) => !r)}
                      style={SECONDARY_BUTTON}
                    >
                      {t(revealToken ? "settings.channels.credentials.hide" : "settings.channels.credentials.show")}
                    </button>
                  ) : null}
                </div>
              </div>

              <div style={colGap(6)}>
                <label htmlFor={`${idPrefix}-discord-app-id`} style={text(13, INK, 500)}>
                  {t("settings.channels.discord.appIdLabel")}
                </label>
                <div style={text(12, MUTED)}>{t("settings.channels.discord.appIdDescription")}</div>
                <input
                  id={`${idPrefix}-discord-app-id`}
                  data-discord-app-id=""
                  type="text"
                  autoComplete="off"
                  spellCheck={false}
                  disabled={savingByob}
                  value={applicationId}
                  placeholder={t("settings.channels.discord.appIdPlaceholder")}
                  onChange={(e) => {
                    setInviteCopied(false);
                    setApplicationId(e.target.value);
                  }}
                  style={{ ...inputStyle(savingByob), fontFamily: MONO }}
                />
                {inviteUrl ? (
                  <div data-discord-invite-box="" style={{ ...boxStyle(), ...colGap(8) }}>
                    <div style={text(12, INK, 500)}>{t("settings.channels.discord.inviteUrlLabel")}</div>
                    <code style={{ ...text(12, MUTED), fontFamily: MONO, overflowWrap: "anywhere" }}>{inviteUrl}</code>
                    <div style={rowCenter}>
                      <button
                        type="button"
                        data-discord-open-invite=""
                        onClick={() => openSafeChannelUrl(inviteUrl)}
                        style={SECONDARY_BUTTON}
                      >
                        {t("settings.channels.discord.openInvite")}
                      </button>
                      <button
                        type="button"
                        data-discord-copy-invite=""
                        onClick={() => void copyInviteUrl()}
                        style={SECONDARY_BUTTON}
                      >
                        {t(inviteCopied ? "settings.channels.discord.copiedInvite" : "settings.channels.discord.copyInvite")}
                      </button>
                    </div>
                  </div>
                ) : null}
              </div>

              <ErrorLine error={byobError} />
              {byobFeedback ? <ChannelNotice tone="muted">{byobFeedback}</ChannelNotice> : null}

              <div style={rowBetween}>
                {byobConnection?.hasBotToken ? (
                  confirmClearByob ? (
                    <div style={{ ...rowBetween, ...boxStyle(DANGER_BORDER), flex: "1 1 100%" }}>
                      <span style={text(12, INK)}>{t("settings.channels.credentials.clearConfirm")}</span>
                      <div style={rowCenter}>
                        <button
                          type="button"
                          disabled={savingByob}
                          onClick={() => setConfirmClearByob(false)}
                          style={SECONDARY_BUTTON}
                        >
                          {t("settings.channels.actions.cancel")}
                        </button>
                        <Button
                          danger
                          disabled={savingByob}
                          onClick={() => void clearByob()}
                          label={t("settings.channels.credentials.clear")}
                        >
                          {t("settings.channels.credentials.clear")}
                        </Button>
                      </div>
                    </div>
                  ) : (
                    <Button
                      danger
                      disabled={savingByob}
                      onClick={() => setConfirmClearByob(true)}
                      label={t("settings.channels.credentials.clear")}
                    >
                      {t("settings.channels.credentials.clear")}
                    </Button>
                  )
                ) : (
                  <span />
                )}
                <ChannelPrimaryButton
                  disabled={savingByob}
                  onClick={() => void saveByob()}
                  dataAttr={{ "data-discord-byob-save": "" }}
                >
                  {savingByob ? t("settings.channels.credentials.verifying") : t("settings.channels.credentials.saveVerify")}
                </ChannelPrimaryButton>
              </div>
            </ChannelDisclosure>
          </>
        )}
      </div>
    </div>
  );
}

function setByobTokenSafe(
  value: string,
  setToken: (next: string) => void,
  setReveal: (next: boolean) => void,
): void {
  setToken(value);
  if (value.length === 0) setReveal(false);
}
