// Settings > Bots (S2e): archive, restore and delete. The main bot can do none of these (the host refuses too). Delete
// names the bot, says what goes, and waits until the person types the bot's exact name (dev-design UX-AGENT-ACTION-01).
// The host deletes only archived bots, so deleting an active bot archives it first.
import { useId, useState } from "react";
import type { BotProfile } from "@goat2/contracts-rs";
import { Button, INK, MUTED, text } from "../../providers/ui.tsx";
import { BORDER, BotCard, fieldStyle, InlineError, SUBTLE, useCardCommand } from "./ui.tsx";

export function ArchivedBanner({ bot, online }: { bot: BotProfile; online: boolean }) {
  const cmd = useCardCommand(bot.botId + ":restore");
  return (
    <div role="status" data-archived-banner="" aria-busy={cmd.busy ? "true" : undefined}
      style={{ alignItems: "center", backgroundColor: SUBTLE, border: "1px solid " + BORDER, borderRadius: 12, display: "flex", flexWrap: "wrap", gap: 12, padding: "12px 16px" }}>
      <div style={{ display: "flex", flex: "1 1 240px", flexDirection: "column", gap: 2, minWidth: 0 }}>
        <span style={text(13, INK, 600)}>{bot.name} is archived</span>
        <span style={text(12, MUTED)}>It takes no messages and its settings are read-only. Restore it to edit or chat with it again.</span>
        {cmd.error ? <InlineError>{cmd.error}</InlineError> : null}
      </div>
      <Button primary disabled={!online || cmd.busy} onClick={() => void cmd.run({ type: "restore_bot", botId: bot.botId }, "The host did not restore the bot.")}>
        {cmd.busy ? "Restoring…" : "Restore bot"}
      </Button>
    </div>
  );
}

export function LifecycleCard({ bot, online, onDeleted }: { bot: BotProfile; online: boolean; onDeleted: (botId: string) => void }) {
  const id = useId();
  const [confirm, setConfirm] = useState<"archive" | "delete" | null>(null);
  const [typed, setTyped] = useState("");
  const cmd = useCardCommand(bot.botId + ":lifecycle");
  const archived = Boolean(bot.archivedAt);
  if (bot.role === "main") {
    return (
      <BotCard title="Lifecycle" data="lifecycle">
        <div style={text(13, MUTED)}>{bot.name} is the main bot of this pool, so it can't be archived or deleted.</div>
      </BotCard>
    );
  }
  const open = (next: "archive" | "delete" | null) => { setConfirm(next); setTyped(""); cmd.setError(null); };
  const archive = async () => {
    const r = await cmd.run({ type: "archive_bot", botId: bot.botId }, "The host did not archive the bot.");
    if (r?.ok) open(null);
  };
  const remove = async () => {
    if (typed !== bot.name) return;
    if (!archived) {
      const r = await cmd.run({ type: "archive_bot", botId: bot.botId }, "The host did not archive the bot before deleting it.");
      if (!r?.ok) return;
    }
    const r = await cmd.run({ type: "delete_bot", botId: bot.botId }, "The host did not delete the bot.");
    if (r?.ok) onDeleted(bot.botId);
    else if (!archived) cmd.setError((r?.error?.message ?? "The host did not delete the bot.") + " " + bot.name + " is archived now; you can restore it or try deleting again.");
  };
  const actionsDisabled = !online || cmd.busy;
  return (
    <BotCard title="Lifecycle" data="lifecycle" busy={cmd.busy}
      description={archived ? bot.name + " is archived. Restore it from the banner above, or delete it for good." : "Archive a bot you don't need now; delete it only when you want it gone for good."}>
      {confirm === null ? (
        <div style={{ display: "flex", flexWrap: "wrap", gap: 8 }}>
          {archived ? null : <Button onClick={() => open("archive")} disabled={actionsDisabled}>Archive bot</Button>}
          <Button danger onClick={() => open("delete")} disabled={actionsDisabled}>Delete permanently</Button>
        </div>
      ) : confirm === "archive" ? (
        <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
          <div style={text(13)}>Archive {bot.name}? It stops taking messages and its routines pause. Its conversation and notes are kept, and you can restore it anytime.</div>
          <div style={{ alignItems: "center", display: "flex", flexWrap: "wrap", gap: 8, justifyContent: "flex-end" }}>
            {cmd.error ? <InlineError>{cmd.error}</InlineError> : null}
            <Button onClick={() => open(null)} disabled={cmd.busy}>Cancel</Button>
            <Button primary onClick={() => void archive()} disabled={actionsDisabled}>{"Archive " + bot.name}</Button>
          </div>
        </div>
      ) : (
        <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
          <div style={text(13)}>
            Delete {bot.name} permanently? This removes {bot.name}'s conversation, the scheduled tasks bound to it, and its own memory and notes from this host. It can't be undone.
            {archived ? null : " " + bot.name + " is archived first, then deleted."}
          </div>
          <label htmlFor={id} style={text(12, MUTED, 500)}>Type <strong style={{ color: INK }}>{bot.name}</strong> to confirm</label>
          <input id={id} aria-label={"Type " + bot.name + " to confirm"} value={typed} autoComplete="off" spellCheck={false}
            onChange={(e) => { setTyped(e.target.value); cmd.setError(null); }} style={fieldStyle(false)} />
          <div style={{ alignItems: "center", display: "flex", flexWrap: "wrap", gap: 8, justifyContent: "flex-end" }}>
            {cmd.error ? <InlineError>{cmd.error}</InlineError> : null}
            <Button onClick={() => open(null)} disabled={cmd.busy}>Cancel</Button>
            <Button danger onClick={() => void remove()} disabled={actionsDisabled || typed !== bot.name}>{"Delete " + bot.name}</Button>
          </div>
        </div>
      )}
    </BotCard>
  );
}
