// 1-Click Multi-Workspace Slack OAuth v2 panel rendered at the top of Settings > Channels > Slack
// when the host advertises `host_status.botChannels`. Supports connecting multiple Slack workspaces,
// focus reconciliation via `channelOAuth`, manual handoff fallback, and per-workspace controls.
import { useState } from "react";
import type { ChannelConnectionConfig } from "@goat2/client/bot-channels";
import type { ChannelOAuthStartResult } from "@goat2/contracts-rs";
import { useWebT } from "../i18n/index.ts";
import { ErrorLine, FAINT, INK, MUTED, text } from "../providers/ui.tsx";
import { resolveWebOAuthCallbackOrigin, type BotChannelHostPort } from "./botChannelHostAdapter.ts";
import {
  ChannelConnectionCard,
  ChannelNotice,
  ChannelOAuthPendingBanner,
  ChannelPrimaryButton,
  openSafeChannelUrl,
} from "./ChannelCommonParts.tsx";
import { CARD_STYLE } from "./projects/styles.tsx";
import type { SlackHostPort } from "./slackHostAdapter.ts";
import type { SlackBotOption } from "./slackSettingsModel.ts";
import { colGap, rowBetween } from "./slackSettingsStyles.ts";

export interface SlackWorkspacesPanelProps {
  readonly port: BotChannelHostPort;
  readonly toolsPort?: SlackHostPort | null | undefined;
  readonly workspaces: readonly ChannelConnectionConfig[];
  readonly availableBots?: readonly SlackBotOption[] | undefined;
  readonly onUpsertWorkspace: (connection: ChannelConnectionConfig) => void;
  readonly onRemoveWorkspace: (connectionId: string) => void;
  readonly onReloadWorkspaces: () => void;
}

export function SlackWorkspacesPanel({
  port,
  toolsPort,
  workspaces,
  availableBots,
  onUpsertWorkspace,
  onRemoveWorkspace,
  onReloadWorkspaces,
}: SlackWorkspacesPanelProps) {
  const t = useWebT();
  const [starting, setStarting] = useState(false);
  const [pending, setPending] = useState<ChannelOAuthStartResult | null>(null);
  const [completing, setCompleting] = useState(false);
  const [oauthError, setOauthError] = useState<string | null>(null);
  const [statusNote, setStatusNote] = useState<string | null>(null);

  const startOAuth = async (connectionId?: string) => {
    setStarting(true);
    setOauthError(null);
    setStatusNote(null);
    try {
      const callbackOrigin = resolveWebOAuthCallbackOrigin();
      const result = await port.startOAuth({
        platform: "slack",
        ...(connectionId ? { connectionId } : {}),
        ...(callbackOrigin ? { callbackOrigin } : {}),
        clientSurface: "web",
      });
      setPending(result);
      openSafeChannelUrl(result.authorizeUrl);
    } catch (error: unknown) {
      setOauthError(error instanceof Error && error.message ? error.message : t("settings.channels.oauth.startFailed"));
    }
    setStarting(false);
  };

  const reconcileOAuth = async () => {
    try {
      const latest = await port.listConnections("slack");
      const beforeIds = new Set(workspaces.map((w) => w.connectionId));
      const added = latest.find((w) => !beforeIds.has(w.connectionId));
      for (const conn of latest) onUpsertWorkspace(conn);
      if (added) {
        setPending(null);
        setStatusNote(t("settings.channels.oauth.completed"));
      }
      onReloadWorkspaces();
    } catch {
      // Focus reconciliation is best-effort; user can still paste handoff code.
    }
  };

  const completeHandoff = async (handoffCode: string) => {
    if (!pending) return;
    setCompleting(true);
    setOauthError(null);
    try {
      const snapshot = await port.completeOAuth({
        platform: "slack",
        state: pending.state,
        handoffCode,
      });
      onUpsertWorkspace(snapshot.connection);
      setPending(null);
      setStatusNote(t("settings.channels.oauth.completed"));
    } catch (error: unknown) {
      setOauthError(error instanceof Error && error.message ? error.message : t("settings.channels.oauth.completeFailed"));
    }
    setCompleting(false);
  };

  return (
    <div data-slack-workspaces-panel="" style={{ ...colGap(16), marginBottom: 18 }}>
      <section data-slack-oauth-card="" style={CARD_STYLE}>
        <div style={rowBetween}>
          <div style={{ ...colGap(4), flex: "1 1 280px", minWidth: 0 }}>
            <h2 style={{ ...text(14, INK, 600), margin: 0 }}>{t("settings.channels.slack.connectTitle")}</h2>
            <p style={{ ...text(12, MUTED), margin: 0 }}>{t("settings.channels.slack.connectDescription")}</p>
          </div>
          <ChannelPrimaryButton
            disabled={starting || completing}
            onClick={() => void startOAuth()}
            dataAttr={{ "data-slack-connect-oauth": "" }}
          >
            {starting
              ? t("settings.channels.slack.connectingCta")
              : workspaces.length > 0
                ? t("settings.channels.slack.addAnotherCta")
                : t("settings.channels.slack.connectCta")}
          </ChannelPrimaryButton>
        </div>

        {pending ? (
          <ChannelOAuthPendingBanner
            platform="slack"
            pending={pending}
            submitting={completing}
            error={oauthError}
            onReconcile={reconcileOAuth}
            onCompleteHandoff={completeHandoff}
            onCancel={() => {
              setPending(null);
              setOauthError(null);
            }}
          />
        ) : (
          <ErrorLine error={oauthError} />
        )}

        {statusNote ? <ChannelNotice tone="muted">{statusNote}</ChannelNotice> : null}
      </section>

      <section aria-labelledby="slack-connected-workspaces" data-slack-workspaces-list="" style={colGap(10)}>
        <h2 id="slack-connected-workspaces" style={{ ...text(13, INK, 600), margin: 0 }}>
          {t("settings.channels.slack.workspacesHeading")}
        </h2>
        {workspaces.length === 0 ? (
          <div data-slack-workspaces-empty="" style={text(12, FAINT)}>
            {t("settings.channels.slack.workspacesEmpty")}
          </div>
        ) : (
          <div style={colGap(12)}>
            {workspaces.map((workspace) => (
              <ChannelConnectionCard
                key={JSON.stringify([workspace.connectionId, workspace.externalScopeId, workspace.mode])}
                slackPort={toolsPort}
                connection={workspace}
                port={port}
                availableBots={availableBots}
                onUpdated={onUpsertWorkspace}
                onRemoved={(connectionId, warning) => {
                  onRemoveWorkspace(connectionId);
                  setStatusNote(warning || t("settings.channels.actions.removed"));
                }}
                onReauthorize={(connectionId) => void startOAuth(connectionId)}
              />
            ))}
          </div>
        )}
      </section>
    </div>
  );
}
