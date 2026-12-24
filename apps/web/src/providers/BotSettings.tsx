// Settings > Bots (S2e, Grok Bot benchmark): pick a bot, then edit it in seven inset cards: Identity, Model,
// Instructions, Memory and isolation, Computers and channels, Visibility and notifications, Lifecycle. Every change goes
// through the host's bot commands (update_bot, archive_bot, restore_bot, delete_bot; create_bot from New bot). A link to a
// bot that is gone, or no bot in the link, shows the main bot. While offline the page keeps drafts and disables saving.
import { useState, type ReactNode } from "react";
import type { BotProfile, RuntimeModeKnown } from "@goat2/contracts-rs";
import { useClient, useHostSelector } from "../host/HostProvider.tsx";
import { BotWorkMachineCard } from "../settings/bot/BotWorkMachineCard.tsx";
import { BotApiCard } from "../settings/bot/BotApiCard.tsx";
import { NewBotDialog } from "../bot-home/NewBot.tsx";
import { hasUnsavedDrafts, orderBots, resolveBot, updateBotDraft, type BotDrafts } from "../settings/bot/botSettingsModel.ts";
import { BotPicker } from "../settings/bot/BotPicker.tsx";
import { IdentityCard, InstructionsCard } from "../settings/bot/editCards.tsx";
import { ArchivedBanner, LifecycleCard } from "../settings/bot/LifecycleCard.tsx";
import { ComputersCard, MemoryCard, VisibilityCard } from "../settings/bot/linkCards.tsx";
import { BackupModelsCard } from "../settings/bot/BackupModelsCard.tsx";
import { FastRepliesCacheCard } from "../settings/bot/FastRepliesCacheCard.tsx";
import { ToolsCard } from "../settings/bot/ToolsCard.tsx";
import { BORDER, BotCard, CardCommandsProvider, InlineError, SUBTLE, fieldStyle, useCardCommand } from "../settings/bot/ui.tsx";
import { useWelcomeBotModel } from "../bot-home/useWelcomeBotModel.ts";
import { DEFAULT_SELECTION, ModelChip, useBotModelChange, type Selection } from "./ModelChip.tsx";
import { Button, FAINT, INK, MUTED, Plus, text, Toggle } from "./ui.tsx";
import { useWebT } from "../i18n/index.ts";

/** The Model card: the composer's model picker, sent with update_bot (defaultModelSelection) for the bot's next turn. */
export function BotModelCard({ name, selection, onChange, error, applying, lockedNote, onRetry }: {
  name: string; selection: Selection | null; onChange: ((s: Selection) => void) | null; error: string | null; applying?: boolean; lockedNote?: string; onRetry?: () => void;
}): ReactNode {
  const tr = useWebT();
  return (
    <BotCard title={tr("settings.bot.model.title")} data="model" busy={applying === true}>
      <div style={{ alignItems: "center", display: "flex", gap: 12 }}>
        <div style={{ ...text(13, MUTED), flexShrink: 0, width: 96 }}>{tr("settings.bot.model.runsOn")}</div>
        <div style={{ flex: "1 1 0%", minWidth: 0 }}>
          <ModelChip variant="field" selection={selection} onChange={onChange} label={name} error={error} {...(applying !== undefined ? { applying } : {})} locked={null} />
        </div>
      </div>
      {onRetry ? <Button onClick={onRetry}>{tr("status.action.retry")}</Button> : null}
      <div style={text(12, FAINT)}>
        {onChange
          ? tr("settings.bot.model.note")
          : onRetry ? null : lockedNote ?? tr("settings.bot.model.connectToChange", { name })}
      </div>
    </BotCard>
  );
}

function BotModelSection({ bot, editable, online }: { bot: BotProfile; editable: boolean; online: boolean }) {
  const tr = useWebT();
  const client = useClient();
  const welcome = useWelcomeBotModel(client, bot.botId, bot.role === "main");
  const cardSelection = useHostSelector((s) => s.state.cards[bot.sessionThreadId]?.engine.modelSelection, Object.is);
  const { change, error, selection, applying } = useBotModelChange(bot.botId, bot.sessionThreadId, cardSelection ?? bot.defaultModelSelection);
  const lockedNote = !online ? tr("settings.bot.model.connectToChange", { name: bot.name }) : tr("settings.bot.model.restoreToChange", { name: bot.name });
  return <>
    <BotModelCard name={bot.name} selection={welcome.kind === "needs-choice" || welcome.kind === "loading" || welcome.kind === "error" ? null : welcome.selected ?? selection ?? DEFAULT_SELECTION} onChange={!editable || welcome.kind === "loading" || welcome.kind === "saving" || (welcome.kind === "error" && !welcome.canChoose) ? null : welcome.kind === "needs-choice" || welcome.kind === "preference" || welcome.kind === "error" ? (next) => { void welcome.choose(next); } : (next) => { welcome.release(); change?.(next); }} error={welcome.error ?? error} applying={applying || welcome.kind === "saving"} lockedNote={lockedNote} {...(welcome.canRetry ? { onRetry: welcome.retry } : {})} />
    {welcome.kind === "needs-choice" || (welcome.kind === "error" && welcome.canChoose) ? null : <>
      <BackupModelsCard bot={bot} selection={welcome.selected ?? cardSelection ?? bot.defaultModelSelection} editable={editable && (welcome.kind === "legacy" || welcome.kind === "ready")} />
      <FastRepliesCacheCard bot={bot} editable={editable && (welcome.kind === "legacy" || welcome.kind === "ready")} />
    </>}
  </>;
}

export function BotRuntimeModeCard({ bot, editable }: { bot: BotProfile; editable: boolean }) {
  const tr = useWebT();
  const cmd = useCardCommand(bot.botId + ":runtime-mode");
  const confirmCmd = useCardCommand(bot.botId + ":final-confirm");
  const finalConfirmOn = bot.finalConfirm === true;
  return <BotCard title={tr("settings.bot.runtimeMode.title")} data="runtime-mode" busy={cmd.busy || confirmCmd.busy}>
    <select aria-label={tr("settings.bot.runtimeMode.title")} value={bot.runtimeMode ?? "full-access"} disabled={!editable || cmd.busy} style={fieldStyle(!editable)}
      onChange={(event) => { void cmd.run({ type: "update_bot", botId: bot.botId, runtimeMode: event.currentTarget.value as RuntimeModeKnown }); }}>
      <option value="approval-required">{tr("settings.bot.runtimeMode.supervised")}</option>
      <option value="auto-accept-edits">{tr("settings.slack.unlinkedMode.autoAcceptEdits")}</option>
      <option value="auto">{tr("settings.slack.unlinkedMode.auto")}</option>
      <option value="full-access">{tr("settings.slack.unlinkedMode.fullAccess")}</option>
    </select>
    {cmd.error ? <InlineError>{cmd.error}</InlineError> : null}
    <div style={{ alignItems: "flex-start", borderTop: "1px solid " + BORDER, display: "flex", gap: 16, justifyContent: "space-between", paddingTop: 12 }}>
      <div style={{ display: "flex", flexDirection: "column", gap: 2, minWidth: 0 }}>
        <span style={text(13, INK, 500)}>{tr("settings.bot.finalConfirm.title")}</span>
        <span style={text(12, MUTED)}>{tr("settings.bot.finalConfirm.description")}</span>
      </div>
      <Toggle
        on={finalConfirmOn}
        label={tr("settings.bot.finalConfirm.title")}
        disabled={!editable || confirmCmd.busy}
        onChange={(next) => { void confirmCmd.run({ type: "update_bot", botId: bot.botId, finalConfirm: next }); }}
      />
    </div>
    {confirmCmd.error ? <InlineError>{confirmCmd.error}</InlineError> : null}
  </BotCard>;
}

function Skeleton() {
  const tr = useWebT();
  const block = (h: number) => <div style={{ backgroundColor: SUBTLE, border: "1px solid " + BORDER, borderRadius: "var(--radius-row)", height: h }} />;
  return (
    <div aria-busy="true" aria-label={tr("settings.bot.loading")} data-bot-settings-loading="" style={{ display: "flex", flexWrap: "wrap", gap: 24 }}>
      <div style={{ flex: "0 0 240px" }}>{block(160)}</div>
      <div style={{ display: "flex", flex: "1 1 420px", flexDirection: "column", gap: 16 }}>{block(180)}{block(96)}{block(220)}</div>
    </div>
  );
}

interface BotSettingsProps {
  /** The bot the settings link names (?botId=); the main bot when null or gone. */
  botId: string | null;
  onSelectBot: (botId: string) => void;
  onOpenSettings: (path: string) => void;
  /** A bot was deleted; the route drops it from the link if it is still the one shown. */
  onBotDeleted: (botId: string) => void;
}

/** Settings > Bots. */
export function BotSettingsMain(props: BotSettingsProps): ReactNode {
  return <CardCommandsProvider><BotSettingsPage {...props} /></CardCommandsProvider>;
}

function BotSettingsPage({ botId, onSelectBot, onOpenSettings, onBotDeleted }: BotSettingsProps): ReactNode {
  const tr = useWebT();
  const bots = useHostSelector((s) => s.state.bots, Object.is);
  const caughtUp = useHostSelector((s) => s.state.cardsCaughtUp, Object.is);
  const online = useHostSelector((s) => s.connection === "open", Object.is);
  const [creating, setCreating] = useState(false);
  // Unsaved edits per bot: switching bots keeps them until they are saved or discarded.
  const [drafts, setDrafts] = useState<Readonly<Record<string, BotDrafts>>>({});
  const updateDraft = <K extends keyof BotDrafts>(id: string, key: K) => (update: (current: BotDrafts[K] | undefined) => BotDrafts[K] | undefined) =>
    setDrafts((all) => updateBotDraft(all, id, key, update));
  const unsavedIds = new Set(Object.keys(drafts).filter((id) => { const b = bots[id]; return b !== undefined && hasUnsavedDrafts(b, drafts[id]); }));
  const ordered = orderBots(bots);
  const bot = resolveBot(bots, botId);
  const loading = bot === null && !caughtUp;
  const archived = Boolean(bot?.archivedAt);
  const editable = online && !archived;
  return (
    <div data-bot-settings="" style={{ alignItems: "flex-start", backgroundColor: "var(--goat2-canvas, #FFFFFF)", display: "flex", flex: "1 1 0%", justifyContent: "center", minWidth: 0, overflow: "auto" }}>
      <div style={{ boxSizing: "border-box", display: "flex", flexDirection: "column", gap: 20, maxWidth: 1000, minHeight: "100%", paddingBlock: 28, paddingInline: 32, width: "100%" }}>
        <header style={{ alignItems: "flex-start", display: "flex", gap: 16, justifyContent: "space-between" }}>
          <div style={{ display: "flex", flexDirection: "column", gap: 4, minWidth: 0 }}>
            <h1 style={{ margin: 0, ...text(20, INK, 600) }}>{tr("settings.bot.title")}</h1>
            <div style={text(13, MUTED)}>{tr("settings.bot.subtitle")}</div>
          </div>
          <Button primary label={tr("settings.bot.newBot")} disabled={!online} onClick={() => setCreating(true)}><Plus />{tr("settings.bot.newBot")}</Button>
        </header>
        {online ? null : (
          <div role="status" data-offline-banner="" style={{ backgroundColor: SUBTLE, border: "1px solid " + BORDER, borderRadius: "var(--radius-row)", padding: "10px 16px", ...text(13, INK) }}>
            {tr("settings.bot.offline")}
          </div>
        )}
        {loading ? <Skeleton /> : (
          <div style={{ alignItems: "flex-start", display: "flex", flexWrap: "wrap", gap: 24 }}>
            <BotPicker ordered={ordered} selectedId={bot?.botId ?? null} unsavedIds={unsavedIds} onSelect={(id) => onSelectBot(id)} />
            {bot ? (
              <div key={bot.botId} data-bot-detail={bot.botId} style={{ display: "flex", flex: "1 1 420px", flexDirection: "column", gap: 16, minWidth: 0 }}>
                {archived ? <ArchivedBanner bot={bot} online={online} /> : null}
                <IdentityCard bot={bot} editable={editable} draft={drafts[bot.botId]?.identity} setDraft={updateDraft(bot.botId, "identity")}
                  sent={drafts[bot.botId]?.identitySent} setSent={updateDraft(bot.botId, "identitySent")} />
                <BotModelSection bot={bot} editable={editable} online={online} />
                <BotWorkMachineCard botId={bot.botId} value={bot.defaultWorkMachineId} editable={editable} />
                <BotRuntimeModeCard bot={bot} editable={editable} />
                <BotApiCard botId={bot.botId} editable={editable} />
                <InstructionsCard bot={bot} editable={editable} draft={drafts[bot.botId]?.instructions} setDraft={updateDraft(bot.botId, "instructions")}
                  sent={drafts[bot.botId]?.instructionsSent} setSent={updateDraft(bot.botId, "instructionsSent")} />
                <ToolsCard bot={bot} editable={editable} />
                <MemoryCard bot={bot} editable={editable} onOpenSettings={onOpenSettings} />
                <ComputersCard onOpenSettings={onOpenSettings} />
                <VisibilityCard onOpenSettings={onOpenSettings} />
                <LifecycleCard bot={bot} online={online} onDeleted={onBotDeleted} />
              </div>
            ) : null}
          </div>
        )}
      </div>
      {creating ? <NewBotDialog scopedMachine={null} onClose={() => setCreating(false)} onCreated={(id) => { setCreating(false); onSelectBot(id); }} /> : null}
    </div>
  );
}
