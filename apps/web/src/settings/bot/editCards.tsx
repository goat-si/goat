// Settings > Bots (S2e): the Identity and Instructions cards. Drafts live on the page per bot (kept across bot switches);
// only touched fields are drafted, so the rest follow the host's profile. A save sends only what changed with update_bot,
// keeps the draft when the host refuses or the connection drops, and on success drops only what it sent: edits typed while
// it was in flight stay.
import { useId } from "react";
import { COLORS, resolveFaceColorKey, SHAPES } from "@goat2/bot-face";
import type { BotFace, BotProfile } from "@goat2/contracts-rs";
import { V1BotFaceAt } from "../../surfaces.ts";
import { Button, INK, MUTED, text } from "../../providers/ui.tsx";
import { characterCount, editIdentity, formatCount, identityChanges, identityValue, INSTRUCTIONS_MAX, instructionsProblem, liveInstructions, rebaseRefusedIdentity, rebaseRefusedInstructions, sentIdentityEdits, settleIdentityEdits, type FieldEdit, type IdentityDraft, type IdentityEdits } from "./botSettingsModel.ts";
import { BORDER, BotCard, FieldLabel, fieldStyle, InlineError, Note, SUBTLE, useCardCommand } from "./ui.tsx";
import { useWebT } from "../../i18n/index.ts";

const SHAPE_IDS = Object.keys(SHAPES);
const COLOR_IDS = Object.keys(COLORS) as Array<keyof typeof COLORS>;

function FaceEditor({ face, disabled, onChange }: { face: BotFace; disabled: boolean; onChange: (face: BotFace) => void }) {
  const tr = useWebT();
  const selectedColor = resolveFaceColorKey(face.color);
  const shuffle = () => onChange({
    ...face,
    shape: SHAPE_IDS[Math.floor(Math.random() * SHAPE_IDS.length)] ?? face.shape,
    color: COLOR_IDS[Math.floor(Math.random() * COLOR_IDS.length)] ?? face.color,
  });
  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
      <div style={{ alignItems: "center", display: "flex", gap: 8, justifyContent: "space-between" }}>
        <span style={text(12, MUTED, 500)}>{tr("settings.bot.identity.shape")}</span>
        <Button onClick={shuffle} disabled={disabled} label={tr("settings.bot.identity.shuffle")}>{tr("settings.bot.identity.shuffle")}</Button>
      </div>
      <div role="group" aria-label={tr("settings.bot.identity.shape")} style={{ display: "flex", flexWrap: "wrap", gap: 4 }}>
        {SHAPE_IDS.map((s) => {
          const on = face.shape === s;
          return (
            <button key={s} type="button" aria-label={tr("settings.bot.identity.shapeAria", { shape: s })} aria-pressed={on} data-shape={s} disabled={disabled} onClick={() => onChange({ ...face, shape: s })}
              style={{ all: "unset", alignItems: "center", backgroundColor: on ? "var(--goat2-selected-strong, #E9E9EC)" : SUBTLE, borderRadius: 10, boxShadow: on ? INK + " 0px 0px 0px 1.5px inset" : undefined, boxSizing: "border-box", cursor: disabled ? "default" : "pointer", display: "flex", height: 40, justifyContent: "center", opacity: disabled && !on ? 0.5 : 1, width: 40 }}>
              <V1BotFaceAt shape={s} color={on ? face.color : "slate"} main={false} size={26} place="list" state="idle" />
            </button>
          );
        })}
      </div>
      <span style={text(12, MUTED, 500)}>{tr("settings.bot.identity.color")}</span>
      <div role="group" aria-label={tr("settings.bot.identity.color")} style={{ display: "flex", flexWrap: "wrap", gap: 12, paddingLeft: 2 }}>
        {COLOR_IDS.map((c) => {
          const on = selectedColor === c;
          return (
            <button key={c} type="button" aria-label={tr("settings.bot.identity.colorAria", { color: COLORS[c].label })} aria-pressed={on} data-color={c} disabled={disabled} onClick={() => onChange({ ...face, color: c })}
              style={{ all: "unset", backgroundColor: COLORS[c].hex, borderRadius: 9999, boxShadow: on ? "var(--goat2-canvas, #FFFFFF) 0px 0px 0px 2px, " + INK + " 0px 0px 0px 3.5px" : undefined, boxSizing: "border-box", cursor: disabled ? "default" : "pointer", height: 24, opacity: disabled && !on ? 0.5 : 1, width: 24 }} />
          );
        })}
      </div>
    </div>
  );
}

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
  const nameMissing = value.name.trim() === "";
  const isMain = bot.role === "main";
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
        {nameMissing ? <InlineError>{tr("settings.bot.identity.nameMissing")}</InlineError> : cmd.error ? <InlineError>{cmd.error}</InlineError> : null}
        <Button onClick={() => { setDraft(() => undefined); cmd.setError(null); }} disabled={!dirty || cmd.busy}>{tr("settings.bot.discard")}</Button>
        <Button primary onClick={() => void save()} disabled={!dirty || nameMissing || !editable || cmd.busy}>{cmd.busy ? tr("settings.bot.saving") : tr("settings.bot.save")}</Button>
      </>}>
      <div style={{ alignItems: "flex-start", display: "flex", gap: 16 }}>
        <div aria-hidden="true" style={{ alignItems: "center", backgroundColor: SUBTLE, border: "1px solid " + BORDER, borderRadius: 14, boxSizing: "border-box", display: "flex", flexShrink: 0, height: 64, justifyContent: "center", width: 64 }}>
          <V1BotFaceAt shape={value.face.shape} color={value.face.color} main={isMain} size={48} place="header" state="idle" />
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
      {isMain
        ? <Note>{tr("settings.bot.identity.mainFace")}</Note>
        : <FaceEditor face={value.face} disabled={!editable} onChange={(face) => edit({ face: { ...face, goat: false } })} />}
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
        {problem ? <InlineError>{problem}</InlineError> : cmd.error ? <InlineError>{cmd.error}</InlineError> : null}
        <Button onClick={() => { setDraft(() => undefined); cmd.setError(null); }} disabled={!dirty || cmd.busy}>{tr("settings.bot.discard")}</Button>
        <Button primary onClick={() => void save()} disabled={!dirty || Boolean(problem) || !editable || cmd.busy}>{cmd.busy ? tr("settings.bot.saving") : tr("settings.bot.save")}</Button>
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
