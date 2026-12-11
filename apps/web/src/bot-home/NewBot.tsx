// New bot (2PU-1, S2e one-step): live through create_bot (docs/structure/30_wire.md). Name and face come first; Purpose and
// Model sit folded under More options, already filled with their defaults (empty purpose, the saved default model),
// so a bot takes one step to make. The previews are GOAT 1's face engine (surfaces.ts V1BotFaceAt, idle); a member bot
// never wears horns (owner FACE FINAL, PRD b794ff3).
import { useId, useState, type ReactNode } from "react";
import { COLORS, resolveFaceColorKey, SHAPES } from "@goat2/bot-face";
import type { BotFace as Face } from "@goat2/contracts-rs";
import { V1BotFaceAt } from "../surfaces.ts";
import * as P from "../paper/parts.tsx";
import { hiddenProps } from "../ui-state/hiddenControl.ts";
import { useClient } from "../host/HostProvider.tsx";
import { useProviderEntries, useProvidersRefused } from "../providers/context.tsx";
import { ModelChip, selectionToSend, startableSelection, type Selection } from "../providers/ModelChip.tsx";
import { Chevron } from "../providers/ui.tsx";
import { useWebT, webT } from "../i18n/index.ts";
import { useWelcomeDefault } from "../onboarding/useWelcomeDefault.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";

const FONT = '"Inter", system-ui, sans-serif';
const INK = "var(--goat2-ink, #111113)", MUTED = "var(--goat2-muted, #5E5E64)", BORDER = "var(--goat2-border, #ECECEE)";
const input = { all: "unset", display: "block", width: "100%", color: INK, fontFamily: FONT, fontSize: 14, lineHeight: "20px" } as const;
const label = { color: MUTED, fontFamily: FONT, fontSize: 12, fontWeight: 500, lineHeight: "16px" } as const;
const box = { borderColor: BORDER, borderRadius: 8, borderStyle: "solid", borderWidth: 1, boxSizing: "border-box", paddingBlock: 10, paddingInline: 12 } as const;
const btn = (name: string, onClick: () => void): P.El => ({ role: "button", tabIndex: 0, "aria-label": name, onClick, onKeyDown: (e) => { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); onClick(); } } });

function TextButton({ el, children, primary = false }: { el: P.El; children: ReactNode; primary?: boolean }) {
  return (
    <div {...el} style={{ alignItems: "center", backgroundColor: primary ? INK : undefined, borderColor: primary ? INK : BORDER, borderRadius: 8, borderStyle: "solid", borderWidth: 1, boxSizing: "border-box", cursor: "pointer", display: "flex", height: 36, paddingInline: 14 }}>
      <span style={{ color: primary ? "var(--goat2-primary-ink, #FFFFFF)" : INK, fontFamily: FONT, fontSize: 14, fontWeight: primary ? 500 : 400, lineHeight: "18px" }}>{children}</span>
    </div>
  );
}

export function NewBotDialog({ onClose, onCreated, initial }: { onClose: () => void; onCreated: (botId: string) => void; initial?: Partial<{ name: string; purpose: string; face: Face; modelSelection: Selection }> | undefined }) {
  const t = useWebT();
  const client = useClient();
  const ids = useId();
  const providerEntries = useProviderEntries();
  const providersRefused = useProvidersRefused();
  const [name, setName] = useState(initial?.name ?? "");
  const [purpose, setPurpose] = useState(initial?.purpose ?? "");
  const [face, setFace] = useState<Face>({ ...(initial?.face ?? { shape: "squircle", color: "goat" }), goat: false });
  const [pickedSelection, setPickedSelection] = useState<Selection | null>(initial?.modelSelection ?? null);
  const [moreOpen, setMoreOpen] = useState(Boolean(initial?.purpose));
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  // A saved default applies until the user picks a provider/model explicitly.
  const savedDefault = useWelcomeDefault();
  const selection = pickedSelection ?? savedDefault;
  const modelName = selection
    ? providerEntries?.find((e) => e.instanceId === selection.instanceId)?.probe.models.find((m) => m.slug === selection.model)?.name ?? selection.model
    : webT("welcome.defaults.chooseModel");
  const shapes = Object.keys(SHAPES);
  const colors = Object.keys(COLORS) as Array<keyof typeof COLORS>;
  const shuffle = () => setFace((f) => {
    const shape = shapes[Math.floor(Math.random() * shapes.length)];
    const color = colors[Math.floor(Math.random() * colors.length)];
    return shape !== undefined && color !== undefined ? { ...f, shape, color } : f;
  });
  const create = async () => {
    if (busy) return;
    if (!name.trim()) { setError(t("settings.bot.identity.nameMissing")); return; }
    setBusy(true); setError(null);
    // The bot's model must be one an enabled provider lists now (startableSelection); otherwise say why.
    const startable = startableSelection(selection, providerEntries, providersRefused);
    if (!startable.ok) { setBusy(false); setError(startable.reason); return; }
    const modelSelection = selectionToSend(startable.selection, providerEntries ?? []);
    const r = await client.command({ type: "create_bot", name: name.trim(), purpose: purpose.trim(), face, modelSelection });
    setBusy(false);
    if (r.ok && r.value?.botId) onCreated(r.value.botId);
    else setError(r.error?.message ?? t("newBot.createFailed"));
  };
  return (
    <div style={{ position: "fixed", inset: 0, zIndex: 50 }} data-new-bot="" onKeyDown={(e) => { if (isImeComposingEvent(e)) return; if (e.key === "Escape") { if (document.querySelector("[data-model-chip-popup]")) return; onClose(); } }}>
      <P.NewBotBackdrop root={{ "data-backdrop": "", onClick: (e) => { if (e.target === e.currentTarget) onClose(); } }}>
        <div role="dialog" aria-modal="true" aria-label={t("nav.newBot")} style={{ backgroundColor: "var(--goat2-popover, #FFFFFF)", borderRadius: 16, boxShadow: "var(--goat2-shadow-dialog, #00000029 0px 24px 64px, #0000000A 0px 0px 0px 1px)", boxSizing: "border-box", display: "flex", flexDirection: "column", flexShrink: 0, maxHeight: "calc(100vh - 32px)", maxWidth: "calc(100vw - 32px)", overflow: "auto", width: 640 }}>
          <div style={{ alignItems: "center", display: "flex", justifyContent: "space-between", paddingBottom: 4, paddingInline: 24, paddingTop: 20 }}>
            <div style={{ color: INK, fontFamily: FONT, fontSize: 16, fontWeight: 600, lineHeight: "20px" }}>{t("nav.newBot")}</div>
            <div {...btn(t("settings.memory.prompt.close"), onClose)} style={{ alignItems: "center", borderRadius: 8, cursor: "pointer", display: "flex", height: 28, justifyContent: "center", width: 28 }}>
              <span aria-hidden="true" style={{ color: "var(--goat2-faint, #8A8A90)", fontFamily: FONT, fontSize: 18, lineHeight: "22px" }}>×</span>
            </div>
          </div>
          <div style={{ alignItems: "center", display: "flex", gap: 24, paddingBlock: 16, paddingInline: 24 }}>
            <div style={{ alignItems: "center", display: "flex", flexDirection: "column", flexShrink: 0, gap: 10, width: 128 }}>
              <div style={{ alignItems: "center", backgroundColor: "var(--goat2-surface-subtle, #F7F7F8)", borderRadius: 16, display: "flex", height: 128, justifyContent: "center", width: 128 }}>
                <V1BotFaceAt shape={face.shape} color={face.color} main={false} size={96} place="header" state="idle" />
              </div>
              <div style={{ display: "flex", gap: 8 }}>
                <div {...btn(t("settings.bot.identity.shuffle"), shuffle)} style={{ ...box, alignItems: "center", cursor: "pointer", display: "flex", height: 30, paddingBlock: 0 }}>
                  <span style={{ color: INK, fontFamily: FONT, fontSize: 13, lineHeight: "16px" }}>{t("settings.bot.identity.shuffle")}</span>
                </div>
                <div {...hiddenProps("bot-photo")} style={{ ...box, alignItems: "center", display: "flex", height: 30, paddingBlock: 0 }}>
                  <span style={{ color: INK, fontFamily: FONT, fontSize: 13, lineHeight: "16px" }}>{t("newBot.upload")}</span>
                </div>
              </div>
            </div>
            <div style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 6, minWidth: 0 }}>
              <label htmlFor={ids + "name"} style={label}>{t("settings.skillsMcp.dialog.nameLabel")}</label>
              <div style={{ ...box, height: 40 }}>
                <input id={ids + "name"} autoFocus aria-label={t("settings.skillsMcp.dialog.nameLabel")} value={name} placeholder={t("newBot.namePlaceholder")} onChange={(e) => { setName(e.target.value); setError(null); }} style={input} />
              </div>
            </div>
          </div>
          <div style={{ display: "flex", flexDirection: "column", gap: 10, paddingBottom: 12, paddingInline: 24 }}>
            <div style={label}>{t("settings.bot.identity.shape")}</div>
            <div role="group" aria-label={t("settings.bot.identity.shape")} style={{ display: "flex", flexWrap: "wrap", gap: 4 }}>{shapes.map((s) => {
              const root = { ...btn(t("settings.bot.identity.shapeAria", { shape: s }), () => setFace((f) => ({ ...f, shape: s }))), "aria-pressed": face.shape === s, "data-shape": s };
              const preview = <V1BotFaceAt shape={s} color={face.shape === s ? face.color : "slate"} main={false} size={30} place="list" state="idle" />;
              return face.shape === s ? <P.ShapeOptionSelected key={s} face={preview} root={root} /> : <P.ShapeOption key={s} face={preview} root={root} />;
            })}</div>
          </div>
          <div style={{ display: "flex", flexDirection: "column", gap: 10, paddingBottom: 16, paddingInline: 24 }}>
            <div style={label}>{t("settings.projects.icon.color")}</div>
            <P.ColorRow>{colors.map((c) => {
              const on = resolveFaceColorKey(face.color) === c;
              const root = { ...btn(t("settings.bot.identity.colorAria", { color: COLORS[c].label }), () => setFace((f) => ({ ...f, color: c }))), "aria-pressed": on, "data-color": c };
              const swatch = <div style={{ backgroundColor: COLORS[c].hex, borderRadius: 9999, boxSizing: "border-box", flexShrink: 0, height: 30, width: 30 }} />;
              return on ? <P.ColorOptionSelected key={c} swatch={swatch} root={root} /> : <P.ColorOption key={c} swatch={swatch} root={root} />;
            })}</P.ColorRow>
          </div>
          <div style={{ borderTop: "1px solid " + BORDER, display: "flex", flexDirection: "column", gap: 12, paddingBlock: 12, paddingInline: 24 }}>
            <button type="button" data-new-bot-more="" aria-expanded={moreOpen} aria-controls={ids + "more"} onClick={() => setMoreOpen((o) => !o)}
              style={{ all: "unset", alignItems: "center", boxSizing: "border-box", cursor: "pointer", display: "flex", gap: 8, minHeight: 28, width: "100%" }}>
              <Chevron open={moreOpen} />
              <span style={{ color: INK, fontFamily: FONT, fontSize: 13, fontWeight: 500, lineHeight: "16px" }}>{t("newBot.moreOptions")}</span>
              <span style={{ color: MUTED, fontFamily: FONT, fontSize: 12, lineHeight: "16px", marginLeft: "auto", minWidth: 0, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                {(purpose.trim() ? purpose.trim() + " · " : "") + modelName}
              </span>
            </button>
            {moreOpen ? (
              <div id={ids + "more"} style={{ display: "flex", flexDirection: "column", gap: 16 }}>
                <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                  <label htmlFor={ids + "purpose"} style={label}>{t("newBot.purpose")}</label>
                  <div style={{ ...box, height: 60 }}>
                    <textarea id={ids + "purpose"} aria-label={t("newBot.purpose")} rows={2} value={purpose} placeholder={t("newBot.purposePlaceholder")} onChange={(e) => setPurpose(e.target.value)} style={{ ...input, resize: "none" }} />
                  </div>
                </div>
                <div style={{ display: "flex", flexDirection: "column", gap: 6, minWidth: 0 }}>
                  <div style={label}>{t("welcome.providers.modelLabel")}</div>
                  <ModelChip variant="field" selection={selection} onChange={(next) => { setPickedSelection(next); setError(null); }} label={name.trim() || t("nav.newBot")} locked={null} />
                </div>
              </div>
            ) : null}
          </div>
          <div style={{ borderTop: "1px solid " + BORDER, display: "flex", gap: 8, justifyContent: "end", paddingBlock: 16, paddingInline: 24 }}>
            {error ? <div role="alert" style={{ alignSelf: "center", color: MUTED, fontFamily: FONT, fontSize: 13, marginRight: "auto" }}>{error}</div> : null}
            <TextButton el={btn(t("welcome.bot.cancel"), onClose)}>{t("welcome.bot.cancel")}</TextButton>
            <TextButton primary el={{ ...btn(t("newBot.create"), () => void create()), "aria-busy": busy }}>{busy ? t("newBot.creating") : t("newBot.create")}</TextButton>
          </div>
        </div>
      </P.NewBotBackdrop>
    </div>
  );
}
