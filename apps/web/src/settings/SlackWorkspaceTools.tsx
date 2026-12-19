import { useId, useRef } from "react";
import type { ChannelConnectionConfig } from "@goat2/client/bot-channels";
import type { SlackToolOptIns } from "@goat2/contracts-rs";
import { useWebT } from "../i18n/index.ts";
import { MUTED, text } from "../providers/ui.tsx";
import type { SlackHostPort } from "./slackHostAdapter.ts";
import { sameOptIns, SlackToolOptInsPanel } from "./SlackToolOptInsPanel.tsx";

type WorkspaceEdit = { tools: SlackToolOptIns } | { token: string | null };

export function SlackWorkspaceTools({ workspace, port, disabled, onSaving, onUpdated }: {
  readonly workspace: ChannelConnectionConfig;
  readonly port: SlackHostPort | null | undefined;
  readonly disabled: boolean;
  readonly onSaving: (busy: boolean) => void;
  readonly onUpdated: (connection: ChannelConnectionConfig) => void;
}) {
  const t = useWebT();
  const idPrefix = useId();
  const current = useRef<ChannelConnectionConfig | null>(null);
  const { connectionId, externalScopeId: teamId, slackToolOptIns: toolOptIns, hasUserToken } = workspace;
  if (!toolOptIns) return null;
  if (!port || !connectionId.trim() || !teamId?.trim()) {
    return <div role="note" style={text(12, MUTED)}>
      {t(!port ? "settings.slack.save.notConnected" : "settings.slack.tools.verifyTeam")}
    </div>;
  }

  const commit = async (edit: WorkspaceEdit) => {
    const { config } = "tools" in edit
      ? await port.saveToolOptIns(connectionId, edit.tools, teamId, toolOptIns)
      : await port.saveSearchToken(connectionId, teamId, edit.token);
    // The card is keyed by connection, team and mode. Never resurrect a removed card,
    // replace a newer grant or roll back routing on a concurrent status refresh.
    const latest = current.current;
    if (!latest) return;
    if (!config || config.connectionId !== connectionId || config.teamId !== teamId ||
        latest.connectionId !== connectionId || latest.externalScopeId !== teamId ||
        !latest.slackToolOptIns || !sameOptIns(latest.slackToolOptIns, toolOptIns) ||
        latest.hasUserToken !== hasUserToken) {
      throw new Error(t("settings.channels.host.unexpectedReply"));
    }
    if ("tools" in edit) {
      if (!config.toolOptIns || !sameOptIns(config.toolOptIns, edit.tools)) {
        throw new Error(t("settings.channels.host.unexpectedReply"));
      }
      onUpdated({ ...latest, slackToolOptIns: config.toolOptIns });
    } else {
      if (config.hasUserToken !== (edit.token !== null)) {
        throw new Error(t("settings.channels.host.unexpectedReply"));
      }
      onUpdated({ ...latest, hasUserToken: config.hasUserToken });
    }
  };
  const save = (edit: WorkspaceEdit) => {
    onSaving(true);
    return commit(edit).finally(() => onSaving(false));
  };

  return (
    <div ref={(element) => { current.current = element ? workspace : null; }}>
      <SlackToolOptInsPanel
        key={JSON.stringify(toolOptIns)}
        config={{ connectionId, toolOptIns, hasUserToken }}
        channels={undefined}
        idPrefix={idPrefix}
        inline
        disabled={disabled}
        onSaveToolOptIns={(_id, tools) => save({ tools })}
        onSaveUserToken={(_id, token) => save({ token })}
      />
    </div>
  );
}
