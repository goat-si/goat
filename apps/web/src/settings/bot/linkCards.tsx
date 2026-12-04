// Settings > Bots (S2e): Memory and isolation, Computers and channels, Visibility and notifications. The memory switch
// is the bot's own setting (update_bot excludeSharedMemory); machines, channels and notifications are shared by every
// bot, so these cards summarize them and open their own settings pages.
import type { BotProfile } from "@goat2/contracts-rs";
import { useFleetFeed } from "../../fleet/useFleetFeed.ts";
import { readHostHomeMetadata } from "../../fleet/fleetControlMeta.ts";
import { Button, INK, MUTED, text, Toggle } from "../../providers/ui.tsx";
import { useShowBotConversationsInThreads, writeShowBotConversationsInThreads } from "./botThreadsVisibility.ts";
import { BotCard, InlineError, Note, useCardCommand } from "./ui.tsx";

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
  const cmd = useCardCommand(bot.botId + ":memory");
  const on = bot.excludeSharedMemory === true;
  const change = (next: boolean) => {
    if (!editable || cmd.busy) return;
    void cmd.run({ type: "update_bot", botId: bot.botId, excludeSharedMemory: next });
  };
  return (
    <BotCard title="Memory and isolation" data="memory" busy={cmd.busy}
      footer={<>
        {cmd.error ? <InlineError>{cmd.error}</InlineError> : null}
        <Button onClick={() => onOpenSettings(SETTINGS_PATHS.memory)}>Open Memory settings</Button>
      </>}>
      <SwitchRow label="Keep memory separate" on={on} disabled={!editable || cmd.busy} onChange={change}
        description={"When on, " + bot.name + " neither reads nor adds to your shared memory (USER.md, the shared MEMORY.md and shared topic pages) and keeps only its own. Its session picks this up with the next message."} />
    </BotCard>
  );
}

export function ComputersCard({ onOpenSettings }: { onOpenSettings: (path: string) => void }) {
  const fleet = useFleetFeed();
  const machines = fleet.snapshot?.machines ?? null;
  const home = readHostHomeMetadata(fleet.snapshot);
  const online = machines?.filter((m) => m.status.state === "online").length ?? 0;
  const summary = machines !== null
    ? (machines.length === 1 ? "1 machine" : machines.length + " machines") + ", " + online + " online"
    : fleet.unavailable ?? (fleet.live ? "Loading machines…" : "Connect to the host to see its machines.");
  return (
    <BotCard title="Computers and channels" data="computers"
      description="Machines and chat channels are shared by all your bots. Manage them on their own pages."
      footer={<>
        <Button onClick={() => onOpenSettings(SETTINGS_PATHS.machines)}>Manage machines</Button>
        <Button onClick={() => onOpenSettings(SETTINGS_PATHS.channels)}>Manage channels</Button>
      </>}>
      <dl style={{ display: "grid", gap: "6px 16px", gridTemplateColumns: "max-content 1fr", margin: 0 }}>
        <dt style={text(13, MUTED)}>Machines</dt>
        <dd data-bot-machines="" style={{ margin: 0, ...text(13), fontVariantNumeric: "tabular-nums" }}>{summary}</dd>
        {home ? <>
          <dt style={text(13, MUTED)}>Home</dt>
          <dd style={{ margin: 0, ...text(13) }}>{home.name}</dd>
        </> : null}
      </dl>
    </BotCard>
  );
}

export function VisibilityCard({ onOpenSettings }: { onOpenSettings: (path: string) => void }) {
  const show = useShowBotConversationsInThreads();
  return (
    <BotCard title="Visibility and notifications" data="visibility"
      footer={<Button onClick={() => onOpenSettings(SETTINGS_PATHS.notifications)}>Bot notifications</Button>}>
      <SwitchRow label="Show bot conversations in Threads" on={show} disabled={false} onChange={(next) => { writeShowBotConversationsInThreads(next); }}
        description="Off keeps bot conversations in Bots only. On also lists them in Threads. Saved on this device only." />
      <Note>Notifications for bot replies and requests are set in Notifications.</Note>
    </BotCard>
  );
}
