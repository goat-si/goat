// Settings > Bots (S2e) picker: the main bot first (Main badge), then active member bots, then archived bots folded
// under "Archived (N)" (open by default while an archived bot is selected). A member bot's color shows only in its face;
// a bot with unsaved edits says so.
import { useState } from "react";
import type { BotProfile } from "@goat2/contracts-rs";
import { V1BotFaceAt } from "../../surfaces.ts";
import { Chevron, FAINT, INK, MUTED, text } from "../../providers/ui.tsx";
import type { OrderedBots } from "./botSettingsModel.ts";
import { BORDER, SUBTLE, SURFACE } from "./ui.tsx";
import { useRemoteBots } from "./RemoteBotsScope.tsx";
import { useWebT } from "../../i18n/index.ts";
import { displayBotPurpose } from "../../bot-home/copy.ts";
import { CARD_SURFACE } from "../../cardSurface.ts";

function BotRow({ bot, selected, unsaved, machineId, onSelect }: { bot: BotProfile; selected: boolean; unsaved: boolean; machineId: string | null; onSelect: (botId: string) => void }) {
  const tr = useWebT();
  const main = bot.role === "main";
  return (
    <button type="button" data-bot-id={bot.botId} aria-current={selected ? "true" : undefined} onClick={() => onSelect(bot.botId)}
      style={{ all: "unset", alignItems: "center", backgroundColor: selected ? "var(--raised-row-selected)" : undefined, borderRadius: "max(1px, calc(var(--radius-control) - 2px))", boxSizing: "border-box", cursor: "pointer", display: "flex", gap: 10, minHeight: 44, padding: "6px 8px", width: "100%" }}>
      <span aria-hidden="true" style={{ display: "flex", flexShrink: 0, opacity: bot.archivedAt ? 0.6 : 1 }}>
        <V1BotFaceAt shape={bot.face.shape} color={bot.face.color} imageUrl={bot.face.imageUrl} imageCrop={bot.face.imageCrop} main={main} size={28} place="list" state="idle" seed={bot.botId} machineId={machineId} />
      </span>
      <span style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", minWidth: 0 }}>
        <span style={{ alignItems: "center", display: "flex", gap: 6, minWidth: 0 }}>
          <span style={{ ...text(13, INK, 500), overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{bot.name}</span>
          {main ? <span data-main-badge="" style={{ ...text(12, MUTED), flexShrink: 0 }}>{tr("settings.bot.picker.main")}</span> : null}
          {unsaved ? <span data-unsaved="" style={{ ...text(12, selected ? MUTED : FAINT), flexShrink: 0, marginLeft: "auto" }}>{tr("settings.bot.picker.unsaved")}</span> : null}
        </span>
        <span style={{ ...text(12, selected ? MUTED : FAINT), overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{displayBotPurpose(bot, tr) || (main ? tr("settings.bot.picker.mainBot") : tr("settings.bot.picker.memberBot"))}</span>
      </span>
    </button>
  );
}

export function BotPicker({ ordered, selectedId, unsavedIds, onSelect }: { ordered: OrderedBots; selectedId: string | null; unsavedIds: ReadonlySet<string>; onSelect: (botId: string) => void }) {
  const tr = useWebT();
  const remoteMachineId = useRemoteBots()?.machine.nodeId ?? null;
  const selectedArchived = ordered.archived.some((b) => b.botId === selectedId);
  // null until the person toggles it: then their choice wins, also while an archived bot is selected.
  const [archivedOpen, setArchivedOpen] = useState<boolean | null>(null);
  const showArchived = archivedOpen ?? selectedArchived;
  const row = (b: BotProfile) => <BotRow key={b.botId} bot={b} selected={b.botId === selectedId} unsaved={unsavedIds.has(b.botId)} machineId={remoteMachineId} onSelect={onSelect} />;
  return (
    <nav aria-label={tr("settings.bot.title")} data-bot-picker=""
      style={{ alignSelf: "flex-start", ...CARD_SURFACE, boxSizing: "border-box", display: "flex", flex: "0 0 240px", flexDirection: "column", gap: 2, padding: 6 }}>
      {ordered.main ? row(ordered.main) : null}
      {ordered.active.map(row)}
      {ordered.archived.length > 0 ? (
        <>
          <button type="button" aria-expanded={showArchived} onClick={() => setArchivedOpen(!showArchived)}
            style={{ all: "unset", alignItems: "center", borderTop: "1px solid " + BORDER, boxSizing: "border-box", cursor: "pointer", display: "flex", gap: 6, marginTop: 4, padding: "10px 8px 6px", width: "100%", ...text(12, MUTED, 500) }}>
            <Chevron open={showArchived} />
            {tr("settings.bot.picker.archived", { count: ordered.archived.length })}
          </button>
          {showArchived ? ordered.archived.map(row) : null}
        </>
      ) : null}
      {ordered.main === null && ordered.active.length === 0 && ordered.archived.length === 0
        ? <div style={{ ...text(12, MUTED), backgroundColor: SUBTLE, borderRadius: "max(1px, calc(var(--radius-control) - 2px))", padding: 10 }}>{tr("settings.bot.picker.empty")}</div>
        : null}
    </nav>
  );
}
