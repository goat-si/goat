// Settings › Bots & Channels (Agents group): strict 720px single-column vertical stack combining
// Bots (list + `>` drill-down to all 7 Bot edit cards) and Channels (Slack `>` drill-down + Telegram/Discord).
import { useState, type ReactNode } from "react";
import type { BotProfile, ChannelPlatform, MachineRef } from "@goat2/contracts-rs";
import { Face } from "../bot-home/Face.tsx";
import { displayBotPurpose } from "../bot-home/copy.ts";
import { BotApiCard } from "./bot/BotApiCard.tsx";
import { BotWorkMachineCard } from "./bot/BotWorkMachineCard.tsx";
import { NewBotDialog } from "../bot-home/NewBot.tsx";
import { useWelcomeBotModel } from "../bot-home/useWelcomeBotModel.ts";
import { useClient, useHostSelector } from "../host/HostProvider.tsx";
import { threadKey } from "../host/threadIdentity.ts";
import { useWebT } from "../i18n/index.ts";
import { BotModelCard, BotRuntimeModeCard } from "../providers/BotSettings.tsx";
import { DEFAULT_SELECTION, useBotModelChange, type Selection } from "../providers/ModelChip.tsx";
import { Button, FAINT, INK, MUTED, Plus, text } from "../providers/ui.tsx";
import { ChannelsSettingsMain } from "./ChannelsSettingsPage.tsx";
import { BackupModelsCard } from "./bot/BackupModelsCard.tsx";
import { FastRepliesCacheCard } from "./bot/FastRepliesCacheCard.tsx";
import { ArchivedBanner, LifecycleCard } from "./bot/LifecycleCard.tsx";
import { ProactiveBotCard } from "./bot/ProactiveBotCard.tsx";
import { ToolsCard } from "./bot/ToolsCard.tsx";
import { hasUnsavedDrafts, orderBots, resolveBot, updateBotDraft, type BotDrafts } from "./bot/botSettingsModel.ts";
import { IdentityCard, InstructionsCard } from "./bot/editCards.tsx";
import { ComputersCard, MemoryCard, VisibilityCard } from "./bot/linkCards.tsx";
import { BORDER, CardCommandsProvider, SUBTLE } from "./bot/ui.tsx";
import { RemoteBotsScope, useBotsScopeMachine, useRemoteBots } from "./bot/RemoteBotsScope.tsx";
import { SettingsScopeSentence, useSettingsMachineScope } from "./settingsScope.tsx";
import { parseSettingsChannel } from "./SettingsMode.tsx";
import { SettingsDrilldownRow, SettingsPageShell, SettingsSkeleton, SettingsSubpageBackButton } from "./SettingsPageShell.tsx";
import { HostErrorText } from "../i18n/HostErrorText";
import { CARD_STYLE, CardHeader, StatusPill } from "./projects/styles.tsx";
import type { SlackBotOption } from "./slackSettingsModel.ts";

function BotModelSection({ bot, editable, online, remoteMachine = null }: { readonly bot: BotProfile; readonly editable: boolean; readonly online: boolean; readonly remoteMachine?: MachineRef | null }) {
  const tr = useWebT();
  const client = useClient();
  // Welcome bot preference reads local clientSettingsCommand; never leak it into a remote machine's main bot.
  const welcome = useWelcomeBotModel(client, bot.botId, bot.role === "main" && !remoteMachine);
  const sessionKey = remoteMachine ? threadKey(bot.sessionThreadId, remoteMachine) : bot.sessionThreadId;
  const cardSelection = useHostSelector((s) => s.state.cards[sessionKey]?.engine.modelSelection, Object.is);
  const { change, error, selection, applying } = useBotModelChange(
    bot.botId,
    sessionKey,
    cardSelection ?? bot.defaultModelSelection,
  );
  const lockedNote = !online
    ? tr("settings.bot.model.connectToChange", { name: bot.name })
    : tr("settings.bot.model.restoreToChange", { name: bot.name });
  return (
    <>
      <BotModelCard
        name={bot.name}
        selection={
          welcome.kind === "needs-choice" || welcome.kind === "loading" || welcome.kind === "error"
            ? null
            : welcome.selected ?? selection ?? DEFAULT_SELECTION
        }
        onChange={
          !editable || welcome.kind === "loading" || welcome.kind === "saving" || (welcome.kind === "error" && !welcome.canChoose)
            ? null
            : welcome.kind === "needs-choice" || welcome.kind === "preference" || welcome.kind === "error"
              ? (next: Selection) => {
                  void welcome.choose(next);
                }
              : (next: Selection) => {
                  welcome.release();
                  change?.(next);
                }
        }
        error={welcome.error ?? error}
        applying={applying || welcome.kind === "saving"}
        lockedNote={lockedNote}
        {...(welcome.canRetry ? { onRetry: welcome.retry } : {})}
      />
      {welcome.kind === "needs-choice" || (welcome.kind === "error" && welcome.canChoose) ? null : (
        <>
          <BackupModelsCard
            bot={bot}
            selection={welcome.selected ?? cardSelection ?? bot.defaultModelSelection}
            editable={editable && (welcome.kind === "legacy" || welcome.kind === "ready")}
          />
          <FastRepliesCacheCard bot={bot} editable={editable && (welcome.kind === "legacy" || welcome.kind === "ready")} />
        </>
      )}
    </>
  );
}

export interface BotsChannelsSettingsMainProps {
  readonly botId: string | null;
  readonly channel: ChannelPlatform | string | null;
  readonly availableBots: ReadonlyArray<SlackBotOption>;
  readonly onSelectBot: (botId: string | null, machineId?: string) => void;
  readonly onOpenChannel: (channel: ChannelPlatform | null) => void;
  readonly onOpenSettings: (path: string) => void;
  readonly onBotDeleted: (botId: string) => void;
}

export function BotsChannelsSettingsMain(props: BotsChannelsSettingsMainProps): ReactNode {
  const tr = useWebT();
  // Another machine: its bots and channels, read and changed there (host_status remoteBots).
  const scopeCtx = useSettingsMachineScope();
  const scoped = useBotsScopeMachine(scopeCtx);
  const scope = scopeCtx?.scope;
  // While a chosen machine resolves, or when it can't, this machine's bots never stand in for it.
  if (scope?.kind === "unavailable" || (scope?.kind === "loading" && scope.pendingMachineId !== "")) {
    return (
      <SettingsPageShell dataPage="bots-channels">
        {scope.kind === "loading" ? (
          <SettingsSkeleton label={tr("settings.scope.loadingEnvironment")} dataAttr={{ "data-bots-scope-pending": "" }} />
        ) : scopeCtx?.visible ? (
          <SettingsScopeSentence compact />
        ) : (
          <div role="status" data-bots-scope-unavailable="" style={{ backgroundColor: SUBTLE, border: "1px solid " + BORDER, borderRadius: 12, padding: "10px 16px", ...text(13, INK) }}>
            {scope.message}
          </div>
        )}
      </SettingsPageShell>
    );
  }
  const page = (
    <CardCommandsProvider>
      <BotsChannelsInner {...props} />
    </CardCommandsProvider>
  );
  if (!scoped) return page;
  const machine = scoped.machine.name.trim() || scoped.machine.nodeId;
  if (!scoped.openable) {
    return (
      <SettingsPageShell dataPage="bots-channels">
        <SettingsScopeSentence compact />
        <div role="status" data-bots-remote-unavailable="" style={{ backgroundColor: SUBTLE, border: "1px solid " + BORDER, borderRadius: 12, padding: "10px 16px", ...text(13, INK) }}>
          {tr("settings.bot.remoteUnavailable", { machine })}
        </div>
      </SettingsPageShell>
    );
  }
  return <RemoteBotsScope key={scoped.machine.nodeId} machine={scoped.machine}>{page}</RemoteBotsScope>;
}

function BotsChannelsInner({
  botId,
  channel,
  availableBots,
  onSelectBot,
  onOpenChannel,
  onOpenSettings,
  onBotDeleted,
}: BotsChannelsSettingsMainProps) {
  const tr = useWebT();
  const remote = useRemoteBots();
  const scope = useSettingsMachineScope();
  const localBots = useHostSelector((s) => s.state.bots, Object.is);
  const localCaughtUp = useHostSelector((s) => s.state.cardsCaughtUp, Object.is);
  const bots = remote ? remote.bots : localBots;
  const caughtUp = remote ? remote.loaded : localCaughtUp;
  const remoteLabel = remote ? remote.machine.name.trim() || remote.machine.nodeId : null;
  const slackBots = remote
    ? Object.values(remote.bots).filter((b) => !b.archivedAt).map((b) => ({ id: b.botId, name: b.name }))
    : availableBots;
  const online = useHostSelector((s) => s.connection === "open", Object.is);
  const [creating, setCreating] = useState(false);
  const [drafts, setDrafts] = useState<Readonly<Record<string, BotDrafts>>>({});

  const updateDraft =
    <K extends keyof BotDrafts>(id: string, key: K) =>
    (update: (current: BotDrafts[K] | undefined) => BotDrafts[K] | undefined) =>
      setDrafts((all) => updateBotDraft(all, id, key, update));

  const unsavedIds = new Set(
    Object.keys(drafts).filter((id) => {
      const b = bots[id];
      return b !== undefined && hasUnsavedDrafts(b, drafts[id]);
    }),
  );
  const ordered = orderBots(bots);
  const flatBots: BotProfile[] = [
    ...(ordered.main ? [ordered.main] : []),
    ...ordered.active,
    ...ordered.archived,
  ];

  // Drill-down 1: Channel Detail (Slack, Discord, or Telegram)
  const activeChannel = parseSettingsChannel(channel);
  if (activeChannel !== null) {
    return (
      <div data-settings-page="bots-channels" style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", minWidth: 0, overflow: "auto" }}>
        <ChannelsSettingsMain
          channel={activeChannel}
          onOpenChannel={onOpenChannel}
          availableBots={slackBots}
        />
      </div>
    );
  }

  // Drill-down 2: Single Bot Detail (720px single column)
  if (botId) {
    const bot = resolveBot(bots, botId);
    const loading = online && bot === null && !caughtUp;
    const archived = Boolean(bot?.archivedAt);
    const editable = online && !archived;
    return (
      <SettingsPageShell dataPage="bots-channels">
        <SettingsSubpageBackButton
          pageLabel={tr("settings.section.botsChannels")}
          onBack={() => onSelectBot(null)}
          dataAttr="bots-channels"
        />
        {online ? null : (
          <div role="status" data-offline-banner="" style={{ backgroundColor: SUBTLE, border: "1px solid " + BORDER, borderRadius: 12, padding: "10px 16px", ...text(13, INK) }}>
            {tr("settings.bot.offline")}
          </div>
        )}
        {loading ? (
          <SettingsSkeleton
            label={tr("settings.bot.loading")}
            rows={3}
            dataAttr={{ "data-bot-settings-loading": "" }}
          />
        ) : bot ? (
          <div key={bot.botId} data-bot-detail={bot.botId} style={{ display: "flex", flexDirection: "column", gap: 16 }}>
            {archived ? <ArchivedBanner bot={bot} online={online} /> : null}
            <IdentityCard
              bot={bot}
              editable={editable}
              draft={drafts[bot.botId]?.identity}
              setDraft={updateDraft(bot.botId, "identity")}
              sent={drafts[bot.botId]?.identitySent}
              setSent={updateDraft(bot.botId, "identitySent")}
            />
            <BotModelSection bot={bot} editable={editable} online={online} remoteMachine={remote?.machine ?? null} />
            <BotWorkMachineCard botId={bot.botId} value={bot.defaultWorkMachineId} editable={editable} machineName={remoteLabel} />
            <BotRuntimeModeCard bot={bot} editable={editable} />
            {remote ? null : <BotApiCard botId={bot.botId} editable={editable} />}
            <InstructionsCard
              bot={bot}
              editable={editable}
              draft={drafts[bot.botId]?.instructions}
              setDraft={updateDraft(bot.botId, "instructions")}
              sent={drafts[bot.botId]?.instructionsSent}
              setSent={updateDraft(bot.botId, "instructionsSent")}
            />
            <ToolsCard bot={bot} editable={editable} />
            <MemoryCard bot={bot} editable={editable} onOpenSettings={onOpenSettings} />
            {bot.role === "main" && !remote ? <ProactiveBotCard editable={editable} /> : null}
            <ComputersCard onOpenSettings={onOpenSettings} />
            <VisibilityCard onOpenSettings={onOpenSettings} />
            <LifecycleCard
              bot={bot}
              online={online}
              onDeleted={(deletedId) => {
                onBotDeleted(deletedId);
                onSelectBot(null);
              }}
            />
          </div>
        ) : online && caughtUp ? (
          <section data-bot-not-found="" style={CARD_STYLE}>
            <CardHeader
              title={tr("settings.bot.notFoundTitle")}
              description={tr("settings.bot.notFoundDetail")}
            />
            <div>
              <Button onClick={() => onSelectBot(null)}>
                {tr("settings.subpage.backTo", { page: tr("settings.section.botsChannels") })}
              </Button>
            </div>
          </section>
        ) : null}
      </SettingsPageShell>
    );
  }

  // Top-level 720px single-column vertical stack: Bots + Channels
  const loading = online && flatBots.length === 0 && !caughtUp;
  return (
    <SettingsPageShell dataPage="bots-channels">
      <header style={{ alignItems: "flex-start", display: "flex", gap: 16, justifyContent: "space-between", flexWrap: "wrap" }}>
        <div style={{ display: "flex", flexDirection: "column", gap: 4, minWidth: 0 }}>
          <h1 style={{ margin: 0, ...text(20, INK, 600) }}>{tr("settings.section.botsChannels")}</h1>
          <p style={{ margin: 0, ...text(13, MUTED) }}>{tr("settings.lead.botsChannels")}</p>
        </div>
        <Button primary label={tr("settings.bot.newBot")} disabled={!online} onClick={() => setCreating(true)}>
          <Plus />
          {tr("settings.bot.newBot")}
        </Button>
      </header>
      <SettingsScopeSentence compact />

      {online ? null : (
        <div role="status" data-offline-banner="" style={{ backgroundColor: SUBTLE, border: "1px solid " + BORDER, borderRadius: 12, padding: "10px 16px", ...text(13, INK) }}>
          {tr("settings.bot.offline")}
        </div>
      )}
      {remoteLabel ? (
        <div data-bots-remote-on="" style={{ display: "flex", flexDirection: "column", gap: 6 }}>
          <div style={text(13, MUTED)}>
            {tr("settings.bot.remoteOn", { machine: remoteLabel })}
          </div>
          {remote?.error ? (
            <div role="alert" style={text(12, "var(--goat2-danger-text, var(--goat2-danger, #B42318))")}>
              <HostErrorText message={remote.error} />
            </div>
          ) : null}
        </div>
      ) : null}

      <section aria-label={tr("help.globalInstructions.title")} data-bots-global-instructions="" style={CARD_STYLE}>
        <SettingsDrilldownRow
          first
          dataAttr={{ "data-bots-global-instructions-row": "" }}
          title={tr("help.globalInstructions.title")}
          subtitle={tr("help.globalInstructions.botsLinkSubtitle")}
          onClick={() => onOpenSettings("/settings/general")}
        />
      </section>

      <section aria-label={tr("settings.section.bots")} data-bots-section="" style={CARD_STYLE}>
        <CardHeader title={tr("settings.bot.title")} description={tr("settings.bot.subtitle")} />
        {loading ? (
          <SettingsSkeleton
            compact
            label={tr("settings.bot.loading")}
            rows={3}
            dataAttr={{ "data-bot-settings-loading": "" }}
          />
        ) : flatBots.length === 0 ? (
          <div style={text(13, MUTED)}>{tr("settings.bot.emptyListDetail")}</div>
        ) : (
          <div data-bots-list="" style={{ display: "flex", flexDirection: "column" }}>
            {flatBots.map((bot, index) => (
              <SettingsDrilldownRow
                key={bot.botId}
                first={index === 0}
                dataAttr={{ "data-bot-row": bot.botId }}
                leading={
                  <Face
                    bot={{
                      botId: bot.botId,
                      name: bot.name,
                      role: bot.role,
                      face: bot.face,
                      threadId: bot.sessionThreadId,
                      card: null,
                      state: "idle",
                    }}
                    size={28}
                  />
                }
                title={bot.name}
                subtitle={displayBotPurpose(bot, tr) || (bot.role === "main" ? tr("settings.lead.goatBotTitle") : undefined)}
                trailing={
                  <span style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
                    {unsavedIds.has(bot.botId) ? <StatusPill label={tr("settings.bot.picker.unsaved")} tone="muted" /> : null}
                    {bot.archivedAt ? <StatusPill label={tr("settings.projects.archived")} tone="muted" /> : null}
                    {bot.role === "main" ? <span style={text(12, FAINT)}>{tr("settings.lead.goatBotTitle")}</span> : null}
                  </span>
                }
                onClick={() => onSelectBot(bot.botId)}
              />
            ))}
          </div>
        )}
      </section>

      <section id="channels" aria-label={tr("settings.section.channels")} style={{ display: "flex", flexDirection: "column" }}>
        <ChannelsSettingsMain
          embedded
          channel={null}
          onOpenChannel={onOpenChannel}
          availableBots={slackBots}
        />
      </section>

      {creating ? (
        <NewBotDialog
          {...(remote || scope?.selectedMachineId ? { scopedMachine: remote?.machine ?? null } : {})}
          onClose={() => setCreating(false)}
          onCreated={(id, machine) => {
            setCreating(false);
            onSelectBot(id, machine?.nodeId);
          }}
        />
      ) : null}
    </SettingsPageShell>
  );
}
