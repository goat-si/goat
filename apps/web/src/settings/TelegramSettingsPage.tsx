// Settings > Channels > Telegram: 1-Click deep-link onboarding (@trygoat_ai_bot), connected
// bots & chats list, honest attachment capability note, and progressive @BotFather BYOB setup.
import { useId, useState, type ReactNode } from "react";
import type { ChannelConnectionConfig, ChannelOAuthStartResult } from "@goat2/contracts-rs";
import { TelegramLogo } from "../bot-home/BotChromeChips.tsx";
import { useWebT } from "../i18n/index.ts";
import { HostErrorText } from "../i18n/HostErrorText";
import { Button, ErrorLine, FAINT, INK, MUTED, text } from "../providers/ui.tsx";
import type { BotChannelHostPort } from "./botChannelHostAdapter.ts";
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
import type { SlackBotOption } from "./slackSettingsModel.ts";
import {
  BORDER,
  DANGER_BORDER,
  MONO,
  boxStyle,
  colGap,
  inputStyle,
  rowBetween,
  rowCenter,
} from "./slackSettingsStyles.ts";

const DEFAULT_TELEGRAM_BOT_HANDLE = "@trygoat_ai_bot";

export interface TelegramSettingsPageProps {
  readonly port: BotChannelHostPort;
  readonly connections: readonly ChannelConnectionConfig[];
  readonly loading?: boolean | undefined;
  readonly loadError?: string | null | undefined;
  readonly availableBots?: readonly SlackBotOption[] | undefined;
  readonly onUpsertConnection: (connection: ChannelConnectionConfig) => void;
  readonly onRemoveConnection: (connectionId: string) => void;
  readonly onRetryLoad?: (() => void) | undefined;
}

export function TelegramSettingsPage({
  port,
  connections,
  loading = false,
  loadError = null,
  availableBots,
  onUpsertConnection,
  onRemoveConnection,
  onRetryLoad,
}: TelegramSettingsPageProps): ReactNode {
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

  const [startingLink, setStartingLink] = useState(false);
  const [pendingLink, setPendingLink] = useState<ChannelOAuthStartResult | null>(null);
  const [completingLink, setCompletingLink] = useState(false);
  const [linkError, setLinkError] = useState<string | null>(null);
  const [pageStatus, setPageStatus] = useState<string | null>(null);

  const [managedBotOpen, setManagedBotOpen] = useState(false);
  const [managedBotName, setManagedBotName] = useState("");
  const [managedBotUsername, setManagedBotUsername] = useState("");

  const [byobOpen, setByobOpen] = useState<boolean>(() => byobConnections.length > 0);
  const [botToken, setBotToken] = useState("");
  const [revealToken, setRevealToken] = useState(false);
  const [savingByob, setSavingByob] = useState(false);
  const [byobError, setByobError] = useState<string | null>(null);
  const [byobFeedback, setByobFeedback] = useState<string | null>(null);
  const [confirmClearByob, setConfirmClearByob] = useState(false);

  const startDeepLink = async (connectionId?: string) => {
    setStartingLink(true);
    setLinkError(null);
    setPageStatus(null);
    try {
      const result = await port.startOAuth({
        platform: "telegram",
        ...(connectionId ? { connectionId } : {}),
        clientSurface: "web",
      });
      setPendingLink(result);
      openSafeChannelUrl(result.authorizeUrl);
    } catch (error: unknown) {
      setLinkError(error instanceof Error && error.message ? error.message : t("settings.channels.oauth.startFailed"));
    }
    setStartingLink(false);
  };

  const reconcileDeepLink = async () => {
    try {
      const latest = await port.listConnections("telegram");
      const beforeIds = new Set(connections.map((c) => c.connectionId));
      const added = latest.find((c) => !beforeIds.has(c.connectionId));
      for (const conn of latest) onUpsertConnection(conn);
      if (added) {
        setPendingLink(null);
        setPageStatus(t("settings.channels.oauth.completed"));
      }
    } catch {
      // Focus reconciliation is best-effort; manual handoff stays open.
    }
  };

  const completeHandoff = async (handoffCode: string) => {
    if (!pendingLink) return;
    setCompletingLink(true);
    setLinkError(null);
    try {
      const snapshot = await port.completeOAuth({
        platform: "telegram",
        state: pendingLink.state,
        handoffCode,
      });
      onUpsertConnection(snapshot.connection);
      setPendingLink(null);
      setPageStatus(t("settings.channels.oauth.completed"));
    } catch (error: unknown) {
      setLinkError(error instanceof Error && error.message ? error.message : t("settings.channels.oauth.completeFailed"));
    }
    setCompletingLink(false);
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
        platform: "telegram",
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
        platform: "telegram",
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

  const activeHandle = pendingLink?.deepLinkBotHandle || DEFAULT_TELEGRAM_BOT_HANDLE;

  return (
    <div
      data-settings-page="telegram"
      data-channel-settings-surface=""
      style={{
        backgroundColor: "var(--surface-well, var(--goat2-canvas, #FFFFFF))",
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
            <TelegramLogo size={22} />
            <span>{t("settings.channels.platform.telegram")}</span>
          </h1>
          <p style={{ ...text(13, MUTED), margin: 0 }}>{t("settings.channels.telegram.subtitle")}</p>
        </header>

        {loading && connections.length === 0 ? (
          <ChannelLoadingSkeleton />
        ) : loadError && connections.length === 0 ? (
          <section role="alert" data-telegram-load-error="" style={{ ...CARD_STYLE, borderColor: DANGER_BORDER }}>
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
            <section data-telegram-deeplink-card="" style={CARD_STYLE}>
              <div style={rowBetween}>
                <div style={{ ...colGap(4), flex: "1 1 280px", minWidth: 0 }}>
                  <h2 style={{ ...text(14, INK, 600), margin: 0 }}>{t("settings.channels.telegram.connectTitle")}</h2>
                  <p style={{ ...text(12, MUTED), margin: 0 }}>{t("settings.channels.telegram.connectDescription")}</p>
                </div>
                <ChannelPrimaryButton
                  disabled={startingLink || completingLink}
                  onClick={() => void startDeepLink()}
                  dataAttr={{ "data-telegram-connect-deeplink": "" }}
                >
                  {startingLink
                    ? t("settings.channels.telegram.connectingCta")
                    : t("settings.channels.telegram.openBotCta", { handle: activeHandle })}
                </ChannelPrimaryButton>
              </div>

              <ChannelCapabilityNote
                platform="telegram"
                capability={{ inboundDirect: false, outboundDirect: false }}
                botHandle={activeHandle}
              />

              {pendingLink ? (
                <ChannelOAuthPendingBanner
                  platform="telegram"
                  pending={pendingLink}
                  submitting={completingLink}
                  error={linkError}
                  onReconcile={reconcileDeepLink}
                  onCompleteHandoff={completeHandoff}
                  onCancel={() => {
                    setPendingLink(null);
                    setLinkError(null);
                  }}
                />
              ) : (
                <ErrorLine error={linkError} />
              )}

              {pageStatus ? <ChannelNotice tone="muted">{pageStatus}</ChannelNotice> : null}
            </section>

            <section aria-labelledby="telegram-connections-heading" data-telegram-connections-list="" style={colGap(10)}>
              <h2 id="telegram-connections-heading" style={{ ...text(13, INK, 600), margin: 0 }}>
                {t("settings.channels.telegram.connectionsHeading")}
              </h2>
              {connections.length === 0 ? (
                <div data-telegram-connections-empty="" style={text(12, FAINT)}>
                  {t("settings.channels.telegram.connectionsEmpty")}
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
                    />
                  ))}
                </div>
              )}
            </section>

            <ChannelDisclosure
              title={t("settings.channels.telegram.managedBotTitle")}
              hint={t("settings.channels.telegram.managedBotHint")}
              open={managedBotOpen}
              onToggle={() => setManagedBotOpen((o) => !o)}
              dataAttr="telegram-managed-bot"
            >
              <p style={{ ...text(12, MUTED), margin: 0 }}>
                {t("settings.channels.telegram.managedBotDescription", { handle: activeHandle })}
              </p>
              <div style={colGap(6)}>
                <label htmlFor={`${idPrefix}-telegram-managed-name`} style={text(13, INK, 500)}>
                  {t("settings.channels.telegram.managedBotNameLabel")}
                </label>
                <input
                  id={`${idPrefix}-telegram-managed-name`}
                  data-telegram-managed-bot-name=""
                  type="text"
                  autoComplete="off"
                  disabled={startingLink || completingLink}
                  value={managedBotName}
                  placeholder={t("settings.channels.telegram.managedBotNamePlaceholder")}
                  onChange={(e) => setManagedBotName(e.target.value)}
                  style={inputStyle(startingLink || completingLink)}
                />
              </div>
              <div style={colGap(6)}>
                <label htmlFor={`${idPrefix}-telegram-managed-username`} style={text(13, INK, 500)}>
                  {t("settings.channels.telegram.managedBotUsernameLabel")}
                </label>
                <input
                  id={`${idPrefix}-telegram-managed-username`}
                  data-telegram-managed-bot-username=""
                  type="text"
                  autoComplete="off"
                  spellCheck={false}
                  disabled={startingLink || completingLink}
                  value={managedBotUsername}
                  placeholder={t("settings.channels.telegram.managedBotUsernamePlaceholder")}
                  onChange={(e) => setManagedBotUsername(e.target.value)}
                  style={{ ...inputStyle(startingLink || completingLink), fontFamily: MONO }}
                />
              </div>
              <div style={{ display: "flex", justifyContent: "flex-end" }}>
                <ChannelPrimaryButton
                  disabled={startingLink || completingLink}
                  onClick={() => void startDeepLink()}
                  dataAttr={{ "data-telegram-managed-bot-launch": "" }}
                >
                  {startingLink
                    ? t("settings.channels.telegram.connectingCta")
                    : t("settings.channels.telegram.managedBotCta")}
                </ChannelPrimaryButton>
              </div>
            </ChannelDisclosure>

            <ChannelDisclosure
              title={t("settings.channels.telegram.byobTitle")}
              hint={t("settings.channels.telegram.byobHint")}
              open={byobOpen}
              onToggle={() => setByobOpen((o) => !o)}
              dataAttr="telegram-byob"
            >
              <ChannelByobConnectionsList
                platform="telegram"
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
                  setByobError(null);
                  setByobFeedback(null);
                  setConfirmClearByob(false);
                }}
                onRemove={async (connectionId) => {
                  const res = await port.removeConnection("telegram", connectionId);
                  onRemoveConnection(connectionId);
                  if (editingByobId === connectionId) setEditingByobId(null);
                  setByobFeedback(res.remoteRevokeWarning || t("settings.channels.actions.removed"));
                }}
              />

              {byobConnections.length > 0 ? (
                <div data-telegram-byob-mode={byobConnection ? "edit" : "add"} style={rowBetween}>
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
              <ol
                data-telegram-botfather-steps=""
                style={{
                  ...boxStyle(BORDER),
                  ...colGap(4),
                  margin: 0,
                  listStyle: "none",
                  padding: "10px 12px",
                  ...text(12, MUTED),
                }}
              >
                <li>{t("settings.channels.telegram.byobStep1")}</li>
                <li>{t("settings.channels.telegram.byobStep2")}</li>
                <li>{t("settings.channels.telegram.byobStep3")}</li>
              </ol>

              <div style={colGap(6)}>
                <div style={rowBetween}>
                  <label htmlFor={`${idPrefix}-telegram-bot-token`} style={text(13, INK, 500)}>
                    {t("settings.channels.telegram.botTokenLabel")}
                  </label>
                  {byobConnection?.hasBotToken ? (
                    <span data-telegram-byob-stored="" style={{ ...text(12, MUTED, 500) }}>
                      {t("settings.channels.credentials.stored")}
                    </span>
                  ) : null}
                </div>
                <div style={text(12, MUTED)}>{t("settings.channels.telegram.botTokenDescription")}</div>
                <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                  <input
                    id={`${idPrefix}-telegram-bot-token`}
                    data-telegram-byob-token=""
                    type={botToken.length > 0 && revealToken ? "text" : "password"}
                    autoComplete="off"
                    spellCheck={false}
                    disabled={savingByob}
                    value={botToken}
                    placeholder={
                      byobConnection?.hasBotToken
                        ? t("settings.channels.credentials.storedPlaceholder")
                        : t("settings.channels.telegram.botTokenPlaceholder")
                    }
                    onChange={(e) => {
                      setByobError(null);
                      setBotToken(e.target.value);
                      if (e.target.value.length === 0) setRevealToken(false);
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
                  dataAttr={{ "data-telegram-byob-save": "" }}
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
