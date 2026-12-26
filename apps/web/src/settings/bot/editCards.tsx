// Settings > Bots (S2e): the Identity and Instructions cards. Drafts live on the page per bot (kept across bot switches);
// only touched fields are drafted, so the rest follow the host's profile. A save sends only what changed with update_bot,
// keeps the draft when the host refuses or the connection drops, and on success drops only what it sent: edits typed while
// it was in flight stay.
import { useId } from "react";
import type { BotFace, BotProfile } from "@goat2/contracts-rs";
import { V1BotFaceAt } from "../../surfaces.ts";
import { BotFacePicker } from "../../bot-home/BotFacePicker.tsx";
import { openMediaStudio } from "../../media-gen/studio.ts";
import { useRemoteBots } from "./RemoteBotsScope.tsx";
import { Button, MUTED, text } from "../../providers/ui.tsx";
import { characterCount, editIdentity, formatCount, identityChangedMeanwhile, identityChanges, identityValue, INSTRUCTIONS_MAX, instructionsChangedMeanwhile, instructionsProblem, liveInstructions, rebaseRefusedIdentity, rebaseRefusedInstructions, sentIdentityEdits, settleIdentityEdits, type FieldEdit, type IdentityDraft, type IdentityEdits } from "./botSettingsModel.ts";
import { BORDER, BotCard, FieldLabel, fieldStyle, InlineError, Note, SUBTLE, useCardCommand } from "./ui.tsx";
import { useWebT } from "../../i18n/index.ts";

export type DraftUpdate<T> = (update: (current: T | undefined) => T | undefined) => void;

export function IdentityCard({ bot, editable, draft, setDraft, sent, setSent }: {
  bot: BotProfile; editable: boolean; draft: IdentityEdits | undefined; setDraft: DraftUpdate<IdentityEdits>; sent: IdentityEdits | undefined; setSent: DraftUpdate<IdentityEdits>;
}) {
  const tr = useWebT();
  const ids = useId();
  const cmd = useCardCommand(bot.botId + ":identity");
  const value: IdentityDraft = identityValue(bot, draft);
  const changes = identityChanges(bot, draft);
  const dirty = Object.keys(changes).length > 0;
  const newer = !cmd.busy && identityChangedMeanwhile(bot, draft);
  const nameMissing = value.name.trim() === "";
  const isMain = bot.role === "main";
  const remoteMachineId = useRemoteBots()?.machine.nodeId ?? null;
  const edit = (patch: Partial<IdentityDraft>) => { setDraft((d) => editIdentity(bot, d, patch, sent)); cmd.setError(null); };
  const save = async () => {
    if (!dirty || nameMissing || !editable || cmd.busy) return;
    const submitted = sentIdentityEdits(bot, draft, changes);
    setSent(() => submitted);
    const r = await cmd.run({ type: "update_bot", botId: bot.botId, ...changes });
    setDraft((d) => (r?.ok ? settleIdentityEdits(d, submitted) : rebaseRefusedIdentity(d, submitted)));
    setSent(() => undefined);
  };
  return (
    <BotCard title={tr("settings.bot.identity.title")} data="identity" busy={cmd.busy} description={tr("settings.bot.identity.description")}
      footer={<>
        {nameMissing ? <InlineError>{tr("settings.bot.identity.nameMissing")}</InlineError> : cmd.error ? <InlineError>{cmd.error}</InlineError> : newer ? <Note>{tr("common.keptTextChanged")}</Note> : null}
        <Button onClick={() => { setDraft(() => undefined); cmd.setError(null); }} disabled={!dirty || cmd.busy}>{tr(newer ? "common.keptTextUseNew" : "settings.bot.discard")}</Button>
        <Button primary onClick={() => void save()} disabled={!dirty || nameMissing || !editable || cmd.busy}>{cmd.busy ? tr("settings.bot.saving") : tr(newer ? "common.keptTextReplace" : "settings.bot.save")}</Button>
      </>}>
      <div style={{ alignItems: "flex-start", display: "flex", gap: 16 }}>
        <div aria-hidden="true" style={{ alignItems: "center", backgroundColor: "var(--surface-code-well)", borderRadius: "var(--radius-control)", boxSizing: "border-box", display: "flex", flexShrink: 0, height: 64, justifyContent: "center", width: 64 }}>
          <V1BotFaceAt shape={value.face.shape} color={value.face.color} imageUrl={value.face.imageUrl} imageCrop={value.face.imageCrop} main={isMain} size={48} place="header" state="idle" seed={bot.botId} machineId={remoteMachineId} />
        </div>
        <div style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 10, minWidth: 0 }}>
          <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <FieldLabel htmlFor={ids + "name"}>{tr("settings.bot.identity.name")}</FieldLabel>
            <input id={ids + "name"} aria-label={tr("settings.bot.identity.name")} aria-required="true" value={value.name} readOnly={!editable}
              onChange={(e) => edit({ name: e.target.value })} style={fieldStyle(!editable)} />
          </div>
          <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <FieldLabel htmlFor={ids + "purpose"}>{tr("settings.bot.identity.purpose")}</FieldLabel>
            <input id={ids + "purpose"} aria-label={tr("settings.bot.identity.purpose")} value={value.purpose} readOnly={!editable} placeholder={tr("settings.bot.identity.purposePlaceholder")}
              onChange={(e) => edit({ purpose: e.target.value })} style={fieldStyle(!editable)} />
          </div>
        </div>
      </div>
      <BotFacePicker
        face={value.face}
        isMain={isMain}
        botName={value.name}
        disabled={!editable || cmd.busy}
        machineId={remoteMachineId}
        onChange={(face) => edit({ face: { ...face, goat: false } })}
        onOpenMediaSettings={() => openMediaStudio()}
      />
    </BotCard>
  );
}

export function InstructionsCard({ bot, editable, draft, setDraft, sent, setSent }: {
  bot: BotProfile; editable: boolean; draft: FieldEdit<string> | undefined; setDraft: DraftUpdate<FieldEdit<string>>; sent: FieldEdit<string> | undefined; setSent: DraftUpdate<FieldEdit<string>>;
}) {
  const tr = useWebT();
  const id = useId();
  const cmd = useCardCommand(bot.botId + ":instructions");
  const saved = bot.instructions ?? "";
  const edit = liveInstructions(bot, draft);
  const value = edit?.value ?? saved;
  const dirty = edit !== undefined && edit.value !== saved;
  const newer = !cmd.busy && instructionsChangedMeanwhile(bot, draft);
  const problem = instructionsProblem(value);
  const save = async () => {
    if (!dirty || problem || !editable || cmd.busy || !edit) return;
    const submitted = edit;
    setSent(() => submitted);
    const r = await cmd.run({ type: "update_bot", botId: bot.botId, instructions: submitted.value.trim() === "" ? "" : submitted.value });
    setDraft((d) => (r?.ok ? (d === submitted ? undefined : d) : rebaseRefusedInstructions(d, submitted)));
    setSent(() => undefined);
  };
  return (
    <BotCard title={tr("settings.bot.instructions.title")} data="instructions" busy={cmd.busy}
      description={tr("settings.bot.instructions.description", { name: bot.name })}
      footer={<>
        {problem ? <InlineError>{problem}</InlineError> : cmd.error ? <InlineError>{cmd.error}</InlineError> : newer ? <Note>{tr("common.keptTextChanged")}</Note> : null}
        <Button onClick={() => { setDraft(() => undefined); cmd.setError(null); }} disabled={!dirty || cmd.busy}>{tr(newer ? "common.keptTextUseNew" : "settings.bot.discard")}</Button>
        <Button primary onClick={() => void save()} disabled={!dirty || Boolean(problem) || !editable || cmd.busy}>{cmd.busy ? tr("settings.bot.saving") : tr(newer ? "common.keptTextReplace" : "settings.bot.save")}</Button>
      </>}>
      <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
        <div style={{ alignItems: "baseline", display: "flex", justifyContent: "space-between" }}>
          <FieldLabel htmlFor={id}>{tr("settings.bot.instructions.title")}</FieldLabel>
          <span data-instructions-count="" style={{ ...text(12, problem ? "var(--goat2-danger, #D83A3A)" : MUTED), fontVariantNumeric: "tabular-nums" }}>
            {formatCount(characterCount(value))} / {formatCount(INSTRUCTIONS_MAX)}
          </span>
        </div>
        <textarea id={id} aria-label={tr("settings.bot.instructions.title")} aria-invalid={problem ? "true" : undefined} value={value} readOnly={!editable} rows={8}
          placeholder={tr("settings.bot.instructions.placeholder")}
          onChange={(e) => { const next = e.target.value; setDraft((d) => ({ value: next, base: sent ? sent.value : liveInstructions(bot, d)?.base ?? saved })); cmd.setError(null); }} style={fieldStyle(!editable, true)} />
      </div>
      <Note>{tr("settings.bot.instructions.clearNote")}</Note>
    </BotCard>
  );
}
