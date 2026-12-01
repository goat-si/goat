// New bot (2PU-1): live through create_bot (docs/structure/30_wire.md). Layout from the board's generated parts. The previews
// are GOAT 1's face engine (@v1/surfaces V1BotFaceAt, idle); a member bot never wears horns (owner FACE FINAL, PRD b794ff3).
import { useState } from "react";
import { COLORS, SHAPES } from "@goat2/bot-face";
import type { BotFace as Face } from "@goat2/contracts-rs";
import { V1BotFaceAt } from "@v1/surfaces";
import * as P from "../paper/parts.tsx";
import { plannedProps } from "../planned/Planned.tsx";
import { useClient } from "../host/HostProvider.tsx";
import { useProviderEntries, useProvidersRefused } from "../providers/context.tsx";
import { DEFAULT_SELECTION, ModelChip, defaultSelection, selectionToSend, startableSelection, type Selection } from "../providers/ModelChip.tsx";
import { isImeComposingEvent } from "../ui-state/ime.ts";

const input = { all: "unset", display: "block", width: "100%", color: "var(--goat2-ink, #111113)", fontFamily: '"Inter", system-ui, sans-serif', fontSize: 14, lineHeight: "20px" } as const;
const btn = (label: string, onClick: () => void): P.El => ({ role: "button", tabIndex: 0, "aria-label": label, onClick, onKeyDown: (e) => { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); onClick(); } } });

export function NewBotDialog({ onClose, onCreated, initial }: { onClose: () => void; onCreated: (botId: string) => void; initial?: Partial<{ name: string; purpose: string; face: Face; modelSelection: Selection }> | undefined }) {
  const client = useClient();
  const providerEntries = useProviderEntries();
  const providersRefused = useProvidersRefused();
  const [name, setName] = useState(initial?.name ?? "");
  const [purpose, setPurpose] = useState(initial?.purpose ?? "");
  const [face, setFace] = useState<Face>({ ...(initial?.face ?? { shape: "squircle", color: "goat" }), goat: false });
  const [pickedSelection, setPickedSelection] = useState<Selection | null>(initial?.modelSelection ?? null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  // Follow the catalog's default until the user picks a provider/model explicitly.
  const selection = pickedSelection ?? defaultSelection(providerEntries);
  const shapes = Object.keys(SHAPES);
  const colors = Object.keys(COLORS) as Array<keyof typeof COLORS>;
  const shuffle = () => setFace((f) => ({ ...f, shape: shapes[Math.floor(Math.random() * shapes.length)]!, color: colors[Math.floor(Math.random() * colors.length)]! }));
  const create = async () => {
    if (busy) return;
    if (!name.trim()) { setError("Give the bot a name."); return; }
    setBusy(true); setError(null);
    // The bot's model must be one an enabled provider lists now (startableSelection); otherwise say why.
    const startable = startableSelection(selection, providerEntries, providersRefused);
    if (!startable.ok) { setBusy(false); setError(startable.reason); return; }
    const modelSelection = selectionToSend(startable.selection, providerEntries ?? []);
    const r = await client.command({ type: "create_bot", name: name.trim(), purpose: purpose.trim(), face, modelSelection });
    setBusy(false);
    if (r.ok && r.value?.botId) onCreated(r.value.botId);
    else setError(r.error?.message ?? "The host did not create the bot.");
  };
  return (
    <div style={{ position: "fixed", inset: 0, zIndex: 50 }} data-new-bot="" onKeyDown={(e) => { if (isImeComposingEvent(e)) return; if (e.key === "Escape") { if (document.querySelector("[data-model-chip-popup]")) return; onClose(); } }}>
      <P.NewBotBackdrop root={{ "data-backdrop": "", onClick: (e) => { if (e.target === e.currentTarget) onClose(); } }}>
        <P.NewBotDialog
          preview={<V1BotFaceAt shape={face.shape} color={face.color} main={false} size={120} place="header" state="idle" />}
          shuffle={btn("Shuffle", shuffle)} upload={plannedProps("bot-settings")} close={btn("Close", onClose)}
          nameInput={<input autoFocus aria-label="Name" value={name} onChange={(e) => setName(e.target.value)} style={input} />}
          purposeInput={<textarea aria-label="What it does" rows={2} value={purpose} onChange={(e) => setPurpose(e.target.value)} style={{ ...input, resize: "none" }} />}
          modelPicker={<ModelChip variant="field" selection={selection ?? DEFAULT_SELECTION} onChange={(next) => { setPickedSelection(next); setError(null); }} label={name.trim() || "New bot"} locked={null} />}
          shapes={<P.ShapeGrid>{shapes.map((s) => {
            const root = { ...btn(`Shape ${s}`, () => setFace((f) => ({ ...f, shape: s }))), "aria-pressed": face.shape === s, "data-shape": s };
            const preview = <V1BotFaceAt shape={s} color={face.shape === s ? face.color : "slate"} main={false} size={30} place="list" state="idle" />;
            return face.shape === s ? <P.ShapeOptionSelected key={s} face={preview} root={root} /> : <P.ShapeOption key={s} face={preview} root={root} />;
          })}</P.ShapeGrid>}
          colors={<P.ColorRow>{colors.map((c) => {
            const root = { ...btn(`Color ${COLORS[c].label}`, () => setFace((f) => ({ ...f, color: c }))), "aria-pressed": face.color === c, "data-color": c };
            const swatch = <div style={{ backgroundColor: COLORS[c].hex, borderRadius: 9999, boxSizing: "border-box", flexShrink: 0, height: 30, width: 30 }} />;
            return face.color === c ? <P.ColorOptionSelected key={c} swatch={swatch} root={root} /> : <P.ColorOption key={c} swatch={swatch} root={root} />;
          })}</P.ColorRow>}
          cancel={btn("Cancel", onClose)} create={{ ...btn("Create bot", () => void create()), "aria-busy": busy }}
          error={error ? <div role="alert" style={{ marginRight: "auto", alignSelf: "center", color: "var(--goat2-muted, #5D5D5D)", fontFamily: '"Inter", system-ui, sans-serif', fontSize: 13 }}>{error}</div> : null}
        />
      </P.NewBotBackdrop>
    </div>
  );
}
