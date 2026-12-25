// Settings > Bots (S2e): archive, restore and delete. The main bot can do none of these (the host refuses too). Delete
// names the bot, says what goes, and waits until the person types the bot's exact name (dev-design UX-AGENT-ACTION-01).
// The host deletes only archived bots, so deleting an active bot archives it first.
import { useState } from "react";
import type { BotProfile } from "@goat2/contracts-rs";
import { Button, INK, MUTED, text } from "../../providers/ui.tsx";
import { DeleteBotDialog } from "./DeleteBotDialog.tsx";
import { BotCard, InlineError, useCardCommand } from "./ui.tsx";
import { useWebT } from "../../i18n/index.ts";
import { CARD_SURFACE } from "../../cardSurface.ts";

export function ArchivedBanner({ bot, online }: { bot: BotProfile; online: boolean }) {
  const tr = useWebT();
  const cmd = useCardCommand(bot.botId + ":restore");
  return (
    <div role="status" data-archived-banner="" aria-busy={cmd.busy ? "true" : undefined}
      style={{ alignItems: "center", ...CARD_SURFACE, display: "flex", flexWrap: "wrap", gap: 12, padding: "12px 16px" }}>
      <div style={{ display: "flex", flex: "1 1 240px", flexDirection: "column", gap: 2, minWidth: 0 }}>
        <span style={text(13, INK, 600)}>{tr("settings.bot.archived.title", { name: bot.name })}</span>
        <span style={text(12, MUTED)}>{tr("settings.bot.archived.body")}</span>
        {cmd.error ? <InlineError>{cmd.error}</InlineError> : null}
      </div>
      <Button primary disabled={!online || cmd.busy} onClick={() => void cmd.run({ type: "restore_bot", botId: bot.botId }, tr("settings.bot.archived.restoreFailed"))}>
        {cmd.busy ? tr("settings.bot.archived.restoring") : tr("settings.bot.archived.restore")}
      </Button>
    </div>
  );
}

export function LifecycleCard({ bot, online, onDeleted }: { bot: BotProfile; online: boolean; onDeleted: (botId: string) => void }) {
  const tr = useWebT();
  const [confirm, setConfirm] = useState<"archive" | "delete" | null>(null);
  const cmd = useCardCommand(bot.botId + ":lifecycle");
  const archived = Boolean(bot.archivedAt);
  if (bot.role === "main") {
    return (
      <BotCard title={tr("settings.bot.lifecycle.title")} data="lifecycle">
        <div style={text(13, MUTED)}>{tr("settings.bot.lifecycle.mainNote", { name: bot.name })}</div>
      </BotCard>
    );
  }
  const open = (next: "archive" | "delete" | null) => { setConfirm(next); cmd.setError(null); };
  const archive = async () => {
    const r = await cmd.run({ type: "archive_bot", botId: bot.botId }, tr("settings.bot.lifecycle.archiveFailed"));
    if (r?.ok) open(null);
  };
  const remove = async () => {
    if (!archived) {
      const r = await cmd.run({ type: "archive_bot", botId: bot.botId }, tr("settings.bot.lifecycle.archiveBeforeDeleteFailed"));
      if (!r?.ok) return;
    }
    const r = await cmd.run({ type: "delete_bot", botId: bot.botId }, tr("settings.bot.lifecycle.deleteFailed"));
    if (r?.ok) onDeleted(bot.botId);
    else if (!archived) cmd.setError(tr("settings.bot.lifecycle.archivedNow", { error: r?.error?.message ?? tr("settings.bot.lifecycle.deleteFailed"), name: bot.name }));
  };
  const actionsDisabled = !online || cmd.busy;
  return (
    <BotCard title={tr("settings.bot.lifecycle.title")} data="lifecycle" busy={cmd.busy}
      description={archived ? tr("settings.bot.lifecycle.descArchived", { name: bot.name }) : tr("settings.bot.lifecycle.descActive")}>
      {confirm !== "archive" ? (
        <div style={{ display: "flex", flexWrap: "wrap", gap: 8 }}>
          {archived ? null : <Button onClick={() => open("archive")} disabled={actionsDisabled}>{tr("settings.bot.lifecycle.archiveBot")}</Button>}
          <Button danger onClick={() => open("delete")} disabled={actionsDisabled}>{tr("settings.bot.lifecycle.deletePermanently")}</Button>
        </div>
      ) : (
        <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
          <div style={text(13)}>{tr("settings.bot.lifecycle.archiveConfirm", { name: bot.name })}</div>
          <div style={{ alignItems: "center", display: "flex", flexWrap: "wrap", gap: 8, justifyContent: "flex-end" }}>
            {cmd.error ? <InlineError>{cmd.error}</InlineError> : null}
            <Button onClick={() => open(null)} disabled={cmd.busy}>{tr("settings.bot.cancel")}</Button>
            <Button primary onClick={() => void archive()} disabled={actionsDisabled}>{tr("settings.bot.lifecycle.archiveName", { name: bot.name })}</Button>
          </div>
        </div>
      )}
      {confirm === "delete" ? (
        <DeleteBotDialog botName={bot.name} archived={archived} busy={cmd.busy} disabled={actionsDisabled} error={cmd.error}
          onTyping={() => cmd.setError(null)} onCancel={() => open(null)} onDelete={() => void remove()} />
      ) : null}
    </BotCard>
  );
}
