// Settings > Channels > Slack > Agent tools: the opt-in Slack tools beyond the connected defaults (reply, thread
// read, reactions, upload). Member lookup, channel history (only allowlisted channels) and search (the owner's user
// token) each need their own Slack permission, so the manifest below follows the tools turned on here.
// The workspace card and legacy setup share drafts and validation. Each supplies its own write-only token operation.
import { useState } from "react";
import type { SlackToolOptIns } from "@goat2/contracts-rs";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { Button, ErrorLine, FAINT, INK, LINE, MUTED, Section, Toggle, text } from "../providers/ui.tsx";
import { SlackChannelPicker, SlackManifestPanel } from "./SlackSetupParts.tsx";
import { classifySlackToken, redactSlackSecrets, slackToolOptInScopes } from "./slackManifest.ts";
import {
  errorMessageOf, isValidSlackChannelId, normalizeSlackChannelId, slackChannelLabel,
  type SlackChannelOption, type SlackConnectionConfig,
} from "./slackSettingsModel.ts";
import { boxStyle, codeChipStyle, colGap, disclosureBtnStyle, inputStyle, rowBetween, rowCenter } from "./slackSettingsStyles.ts";

export interface SlackToolOptInsPanelProps {
  readonly config: Pick<SlackConnectionConfig, "connectionId" | "toolOptIns" | "hasUserToken">;
  readonly inline?: boolean;
  readonly disabled?: boolean;
  readonly channels: ReadonlyArray<SlackChannelOption> | undefined;
  readonly idPrefix: string;
  readonly onSaveToolOptIns?: ((connectionId: string, optIns: SlackToolOptIns) => Promise<void>) | undefined;
  readonly onSaveUserToken?: ((connectionId: string, token: string | null) => Promise<void>) | undefined;
}

type ToolKey = "members" | "history" | "search";

/** An older host sends no opt-ins: every tool reads as off. */
export const NO_SLACK_TOOL_OPT_INS: SlackToolOptIns = { members: false, history: false, historyChannelIds: [], search: false };

const TOOLS: ReadonlyArray<{ readonly key: ToolKey; readonly title: WebTranslationKey; readonly description: WebTranslationKey }> = [
  { key: "members", title: "settings.slack.tools.members.title", description: "settings.slack.tools.members.description" },
  { key: "history", title: "settings.slack.tools.history.title", description: "settings.slack.tools.history.description" },
  { key: "search", title: "settings.slack.tools.search.title", description: "settings.slack.tools.search.description" },
];

export function sameOptIns(a: SlackToolOptIns, b: SlackToolOptIns): boolean {
  return (
    a.members === b.members && a.history === b.history && a.search === b.search &&
    a.historyChannelIds.length === b.historyChannelIds.length && a.historyChannelIds.every((id, i) => id === b.historyChannelIds[i])
  );
}

function scopesOf(key: ToolKey): string {
  const scopes = slackToolOptInScopes({ [key]: true });
  return [...scopes.bot, ...scopes.user].join(", ");
}

export function SlackToolOptInsPanel({ config, channels, idPrefix, inline = false, disabled, onSaveToolOptIns, onSaveUserToken }: SlackToolOptInsPanelProps) {
  const t = useWebT();
  const saved = config.toolOptIns ?? NO_SLACK_TOOL_OPT_INS;
  const hasUserToken = config.hasUserToken === true;
  const [draft, setDraftState] = useState<SlackToolOptIns>(saved);
  const [channelInput, setChannelInput] = useState("");
  const [channelError, setChannelError] = useState<string | null>(null);
  const [token, setToken] = useState("");
  const [saving, setSaving] = useState(false);
  const busy = saving || disabled === true;
  const [error, setError] = useState<string | null>(null);
  const [status, setStatus] = useState<string | null>(null);
  const [manifestOpen, setManifestOpen] = useState(false);
  const dirty = !sameOptIns(draft, saved);
  const tokenKind = classifySlackToken(token);

  const setDraft = (next: SlackToolOptIns) => {
    if (!next.search && !hasUserToken) setToken("");
    setDraftState(next);
    setStatus(null);
    setError(null);
  };
  const run = (work: () => Promise<void>, done: WebTranslationKey) => {
    setSaving(true);
    setError(null);
    setStatus(null);
    void work().then(
      () => {
        setStatus(t(done));
        setSaving(false);
      },
      (caught: unknown) => {
        setError(redactSlackSecrets(errorMessageOf(caught, t("settings.slack.tools.saveFailed"))));
        setSaving(false);
      },
    );
  };
  const addChannel = (raw: string) => {
    const id = normalizeSlackChannelId(raw);
    if (!isValidSlackChannelId(id)) {
      setChannelError(t("settings.slack.tools.history.invalid"));
      return;
    }
    setChannelError(null);
    setChannelInput("");
    if (!draft.historyChannelIds.includes(id)) setDraft({ ...draft, historyChannelIds: [...draft.historyChannelIds, id] });
  };

  const historyEditor = draft.history ? (
    <div data-slack-history-channels="" style={inline ? rowCenter : colGap(8)}>
      {inline ? <span style={text(12, MUTED, 500)}>{t("settings.slack.tools.history.channels")}</span> : null}
      {channels && channels.length > 0 ? (
        <SlackChannelPicker kind="history" channels={channels} excludeIds={draft.historyChannelIds} disabled={busy} onPick={addChannel} />
      ) : null}
      <div style={{ ...rowCenter, flexWrap: "nowrap", minWidth: 0 }}>
        <input
          id={idPrefix + "-history-channel"} type="text" value={channelInput} disabled={busy} placeholder="C0123456789"
          aria-label={t("settings.slack.tools.history.inputAria")} onChange={(e) => setChannelInput(e.target.value)}
          style={{ ...inputStyle(busy), maxWidth: inline ? 148 : 220, minWidth: 0, flex: "1 1 auto" }}
        />
        <Button onClick={() => addChannel(channelInput)} disabled={busy || channelInput.trim() === ""}>{t("settings.slack.tools.history.add")}</Button>
      </div>
      <ErrorLine error={channelError} />
      {draft.historyChannelIds.length === 0 ? (
        <div role="note" style={text(12, INK)}>{t("settings.slack.tools.history.empty")}</div>
      ) : (
        <div role="list" style={rowCenter}>
          {draft.historyChannelIds.map((id) => (
            <div role="listitem" key={id} data-slack-history-channel={id} style={rowCenter}>
              <span style={codeChipStyle}>{slackChannelLabel(channels, id) ?? id}</span>
              <Button
                disabled={busy} label={t("settings.slack.tools.history.removeAria", { channel: id })}
                onClick={() => setDraft({ ...draft, historyChannelIds: draft.historyChannelIds.filter((c) => c !== id) })}
              >
                {t("settings.slack.tools.history.remove")}
              </Button>
            </div>
          ))}
        </div>
      )}
    </div>
  ) : null;
  const tokenEditor = draft.search || (inline && hasUserToken) ? (
    <div data-slack-search-token="" style={colGap(8)}>
      <div role="note" style={text(12, hasUserToken ? MUTED : INK)}>
        {t(hasUserToken ? "settings.slack.tools.search.tokenStored" : inline ? "settings.slack.tools.search.workspaceToken" : "settings.slack.tools.search.tokenMissing")}
      </div>
      <div style={rowCenter}>
        <input
          id={idPrefix + "-user-token"} type="password" autoComplete="off" value={token} disabled={busy}
          aria-label={t("settings.slack.tools.search.tokenLabel")} placeholder={inline ? t("settings.slack.tools.search.tokenLabel") : undefined}
          onChange={(e) => setToken(e.target.value)} style={{ ...inputStyle(busy), maxWidth: 320 }}
        />
        <Button
          disabled={busy || tokenKind !== "user" || onSaveUserToken === undefined}
          onClick={() => run(async () => { await onSaveUserToken?.(config.connectionId, token.trim()); setToken(""); }, "settings.slack.tools.search.tokenSaved")}
        >
          {t("settings.slack.tools.search.saveToken")}
        </Button>
        {hasUserToken ? (
          <Button danger disabled={busy || onSaveUserToken === undefined} onClick={() => run(async () => { await onSaveUserToken?.(config.connectionId, null); setToken(""); }, "settings.slack.tools.search.tokenRemoved")}>
            {t("settings.slack.tools.search.removeToken")}
          </Button>
        ) : null}
      </div>
      {token.trim() !== "" && tokenKind !== "user" ? <ErrorLine error={t("settings.slack.tools.search.tokenInvalid")} /> : null}
    </div>
  ) : null;
  const saveButton = (
    <Button
      primary disabled={busy || !dirty || onSaveToolOptIns === undefined || (inline && token.trim() !== "")} label={t("settings.slack.tools.saveAria")}
      onClick={() => run(async () => onSaveToolOptIns?.(config.connectionId, draft), "settings.slack.tools.saved")}
    >
      {saving ? t("settings.slack.tools.saving") : t("settings.slack.tools.save")}
    </Button>
  );

  const hasUnsaved = dirty || token.trim().length > 0;

  if (inline) {
    return (
      <section aria-label={t("settings.slack.tools.title")} data-slack-tool-opt-ins="" data-settings-unsaved-draft={hasUnsaved ? "true" : undefined} style={{ ...colGap(10), borderTop: `1px solid ${LINE}`, paddingTop: 10 }}>
        <div style={rowBetween}>
          <div style={rowCenter}>
            <span style={text(13, INK, 600)}>{t("settings.slack.tools.title")}</span>
            {dirty ? <span style={text(12, MUTED)}>{t("settings.slack.tools.unsaved")}</span> : null}
            {status ? <span role="status" style={text(12, MUTED)}>{status}</span> : null}
          </div>
          {saveButton}
        </div>
        <div style={rowBetween}>
          {TOOLS.map((tool) => (
            <div key={tool.key} data-slack-tool={tool.key} style={rowCenter}>
              <Toggle on={draft[tool.key]} disabled={busy} label={t(tool.title)}
                title={t(tool.description) + " " + t("settings.slack.tools.scopes", { scopes: scopesOf(tool.key) })}
                onChange={(on) => setDraft({ ...draft, [tool.key]: on })} />
              <span style={text(13, INK, 500)}>{t(tool.title)}</span>
            </div>
          ))}
        </div>
        {historyEditor}
        {!draft.history && draft.historyChannelIds.length > 0 ? (
          <div style={{ ...rowCenter, ...text(12, MUTED), overflowWrap: "anywhere" }}>
            <span>{t("settings.slack.tools.history.channels")}</span>
            {draft.historyChannelIds.map((id) => <span key={id} style={codeChipStyle}>{id}</span>)}
          </div>
        ) : null}
        {tokenEditor}
        <ErrorLine error={error} />
      </section>
    );
  }

  return (
    <Section title={t("settings.slack.tools.title")}>
      <div data-slack-tool-opt-ins="" data-settings-unsaved-draft={hasUnsaved ? "true" : undefined} style={colGap(12)}>
        <div style={text(12, MUTED)}>{t("settings.slack.tools.intro")}</div>
        {TOOLS.map((tool) => (
          <div key={tool.key} data-slack-tool={tool.key} style={{ ...boxStyle(), ...colGap(8) }}>
            <div style={rowBetween}>
              <div style={{ ...colGap(4), minWidth: 0, flex: "1 1 0%" }}>
                <div style={text(13, INK, 500)}>{t(tool.title)}</div>
                <div style={text(12, MUTED)}>{t(tool.description)}</div>
                <div style={text(12, FAINT)}>{t("settings.slack.tools.scopes", { scopes: scopesOf(tool.key) })}</div>
              </div>
              <Toggle on={draft[tool.key]} disabled={busy} label={t(tool.title)} onChange={(on) => setDraft({ ...draft, [tool.key]: on })} />
            </div>
            {tool.key === "history" ? historyEditor : null}
            {tool.key === "search" ? tokenEditor : null}
          </div>
        ))}
        <div style={colGap(8)}>
          <button type="button" aria-expanded={manifestOpen} data-slack-tools-manifest-toggle="" onClick={() => setManifestOpen((o) => !o)} style={disclosureBtnStyle}>
            <span>{t(manifestOpen ? "settings.slack.tools.manifest.hide" : "settings.slack.tools.manifest.show")}</span>
          </button>
          <div style={text(12, MUTED)}>{t("settings.slack.tools.manifest.note")}</div>
          {manifestOpen ? <SlackManifestPanel idPrefix={idPrefix + "-tools"} toolOptIns={draft} /> : null}
        </div>
        <div style={rowBetween}>
          <div style={{ ...colGap(4), minWidth: 0 }}>
            {error ? <ErrorLine error={error} /> : status ? <div role="status" style={text(12, MUTED)}>{status}</div> : (
              <div style={text(12, dirty ? INK : MUTED)}>{t(dirty ? "settings.slack.tools.unsaved" : "settings.slack.tools.allSaved")}</div>
            )}
          </div>
          {saveButton}
        </div>
      </div>
    </Section>
  );
}
