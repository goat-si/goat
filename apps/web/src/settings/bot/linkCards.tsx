// Settings > Bots (S2e): Memory and isolation, Computers and channels, Visibility and notifications. The memory switch
// is the bot's own setting (update_bot excludeSharedMemory); machines, channels and notifications are shared by every
// bot, so these cards summarize them and open their own settings pages.
import type { BotProfile } from "@goat2/contracts-rs";
import { useFleetFeed } from "../../fleet/useFleetFeed.ts";
import { readHostHomeMetadata } from "../../fleet/fleetControlMeta.ts";
import { machineOnline } from "../../fleet/machineState.ts";
import { Button, INK, MUTED, text, Toggle } from "../../providers/ui.tsx";
import { useShowBotConversationsInThreads, writeShowBotConversationsInThreads } from "./botThreadsVisibility.ts";
import { BotCard, InlineError, Note, useCardCommand } from "./ui.tsx";
import { useWebT } from "../../i18n/index.ts";

export const SETTINGS_PATHS = {
  memory: "/settings/memory",
  machines: "/settings/machines",
  channels: "/settings/channels",
  notifications: "/settings/notifications",
} as const;

function SwitchRow({ label, description, on, disabled, onChange }: { label: string; description: string; on: boolean; disabled: boolean; onChange: (on: boolean) => void }) {
  return (
    <div style={{ alignItems: "flex-start", display: "flex", gap: 16, justifyContent: "space-between" }}>
      <div style={{ display: "flex", flexDirection: "column", gap: 2, minWidth: 0 }}>
        <span style={text(13, INK, 500)}>{label}</span>
        <span style={text(12, MUTED)}>{description}</span>
      </div>
      <Toggle on={on} label={label} disabled={disabled} onChange={onChange} />
    </div>
  );
}

export function MemoryCard({ bot, editable, onOpenSettings }: { bot: BotProfile; editable: boolean; onOpenSettings: (path: string) => void }) {
  const tr = useWebT();
  const cmd = useCardCommand(bot.botId + ":memory");
  const on = bot.excludeSharedMemory === true;
  const change = (next: boolean) => {
    if (!editable || cmd.busy) return;
    void cmd.run({ type: "update_bot", botId: bot.botId, excludeSharedMemory: next });
  };
  return (
    <BotCard title={tr("settings.bot.memory.title")} data="memory" busy={cmd.busy}
      footer={<>
        {cmd.error ? <InlineError>{cmd.error}</InlineError> : null}
        <Button onClick={() => onOpenSettings(SETTINGS_PATHS.memory)}>{tr("settings.bot.memory.open")}</Button>
      </>}>
      <SwitchRow label={tr("settings.bot.memory.separate")} on={on} disabled={!editable || cmd.busy} onChange={change}
        description={tr("settings.bot.memory.separateDescription", { name: bot.name })} />
    </BotCard>
  );
}

export function ComputersCard({ onOpenSettings }: { onOpenSettings: (path: string) => void }) {
  const tr = useWebT();
  const fleet = useFleetFeed();
  const machines = fleet.snapshot?.machines ?? null;
  const home = readHostHomeMetadata(fleet.snapshot);
  const online = machines?.filter((m) => machineOnline(m.status)).length ?? 0;
  const summary = machines !== null
    ? (machines.length === 1 ? tr("settings.bot.computers.machinesOne", { online }) : tr("settings.bot.computers.machinesOther", { count: machines.length, online }))
    : fleet.unavailable ?? (fleet.live ? tr("settings.bot.computers.loading") : tr("settings.bot.computers.connect"));
  return (
    <BotCard title={tr("settings.bot.computers.title")} data="computers"
      description={tr("settings.bot.computers.description")}
      footer={<>
        <Button onClick={() => onOpenSettings(SETTINGS_PATHS.machines)}>{tr("settings.bot.computers.manageMachines")}</Button>
        <Button onClick={() => onOpenSettings(SETTINGS_PATHS.channels)}>{tr("settings.bot.computers.manageChannels")}</Button>
      </>}>
      <dl style={{ display: "grid", gap: "6px 16px", gridTemplateColumns: "max-content 1fr", margin: 0 }}>
        <dt style={text(13, MUTED)}>{tr("settings.bot.computers.machines")}</dt>
        <dd data-bot-machines="" style={{ margin: 0, ...text(13), fontVariantNumeric: "tabular-nums" }}>{summary}</dd>
        {home ? <>
          <dt style={text(13, MUTED)}>{tr("settings.bot.computers.home")}</dt>
          <dd style={{ margin: 0, ...text(13) }}>{home.name}</dd>
        </> : null}
      </dl>
    </BotCard>
  );
}

export function VisibilityCard({ onOpenSettings }: { onOpenSettings: (path: string) => void }) {
  const tr = useWebT();
  const show = useShowBotConversationsInThreads();
  return (
    <BotCard title={tr("settings.bot.visibility.title")} data="visibility"
      footer={<Button onClick={() => onOpenSettings(SETTINGS_PATHS.notifications)}>{tr("settings.bot.visibility.notifications")}</Button>}>
      <SwitchRow label={tr("settings.bot.visibility.showInThreads")} on={show} disabled={false} onChange={(next) => { writeShowBotConversationsInThreads(next); }}
        description={tr("settings.bot.visibility.showDescription")} />
      <Note>{tr("settings.bot.visibility.note")}</Note>
    </BotCard>
  );
}
