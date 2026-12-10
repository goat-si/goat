// The bot face gallery (board 2D0-1): shapes, colors and states. The faces are drawn by the app's face engine (GOAT 1's,
// lifted in apps/web: one engine for every bot, owner FACE FINAL), passed in as renderFace; this package holds the shapes
// and colors only.
import { useState, type CSSProperties, type ReactNode } from "react";
import { COLORS, DEFAULT_FACE, SHAPES } from "./shapes.ts";

/** The face states every bot shares (GOAT 1 face.ts). */
export type FaceGalleryState = "idle" | "reading" | "working" | "waiting" | "failed" | "finished" | "sleeping";
export type RenderFace = (face: { readonly shape: string; readonly color: string; readonly main: boolean }, size: number, state: FaceGalleryState) => ReactNode;

const muted = "#5E5E64", faint = "#8A8A90";
const row: CSSProperties = { borderTop: "1px solid #ECECEE", display: "flex", gap: 40, padding: "32px 56px" };
const caption: CSSProperties = { fontSize: 12, lineHeight: "16px", color: faint };
function Section({ title, description, children }: { title: string; description: string; children: ReactNode }) {
  return <section style={row}><div style={{ width: 300, flexShrink: 0, fontSize: 13, lineHeight: "20px", color: muted }}><strong style={{ color: "#111113", display: "block", marginBottom: 6 }}>{title}</strong>{description}</div>{children}</section>;
}
function Item({ children, label, width = 76 }: { children: ReactNode; label: string; width?: number }) {
  return <div style={{ width, flexShrink: 0, display: "flex", alignItems: "center", flexDirection: "column", gap: 8 }}>{children}<span style={caption}>{label}</span></div>;
}
const shapeNames = Object.keys(SHAPES);
const colorNames = Object.keys(COLORS) as (keyof typeof COLORS)[];
const states: { label: string; state: FaceGalleryState }[] = [
  { label: "Idle", state: "idle" }, { label: "Reading", state: "reading" }, { label: "Working", state: "working" },
  { label: "Waiting for you", state: "waiting" }, { label: "Last run failed", state: "failed" }, { label: "Finished", state: "finished" }, { label: "Sleeping", state: "sleeping" },
];
export function FaceGallery({ renderFace }: { renderFace: RenderFace }) {
  const [previewShape, setPreviewShape] = useState("goat");
  const [previewState, setPreviewState] = useState<FaceGalleryState>("idle");
  const goat = { shape: "goat", color: "zinc", main: true };
  return <main style={{ "--goat2-main-face-ink": "#18181B", "--goat-face-eyes": "#FFFFFF", width: 1440, background: "white", color: "#111113", fontFamily: 'Inter, system-ui, sans-serif', boxSizing: "border-box" } as CSSProperties}>
    <header style={{ display: "flex", alignItems: "center", gap: 24, padding: "36px 32px", width: "min(100%, 100vw)", boxSizing: "border-box", flexWrap: "wrap" }}>
      <div style={{ width: "min(380px, 100%)", flexShrink: 1, display: "flex", flexDirection: "column", gap: 10 }}><span style={{ ...caption, letterSpacing: ".04em" }}>GOAT · BOT FACES</span><div style={{ fontSize: 40, fontWeight: 600, letterSpacing: "-.03em", lineHeight: "44px", color: "#0B0B0C" }}>One face engine for every bot.</div><div style={{ color: muted, fontSize: 15, lineHeight: "22px" }}>GOAT uses the original front-facing app mark. Member bots use their profile shapes and colors. Move the pointer around the page to turn their heads.</div></div>
      <div style={{ display: "grid", justifyItems: "center", gap: 8 }}>
        <div style={{ display: "grid", placeItems: "center", width: 228, height: 228,
          ...(previewShape === "goat" ? { background: "#18181B", borderRadius: "22%", "--goat2-main-face-ink": "#F4F4F5", "--goat-face-eyes": "#18181B" } : {})
        } as CSSProperties}>
          {renderFace(previewShape === "goat" ? goat : { ...DEFAULT_FACE, shape: previewShape, main: false }, 160, previewState)}
        </div>
        <div style={{ display: "flex", gap: 12 }}>
          <select aria-label="Preview shape" value={previewShape} onChange={e => setPreviewShape(e.target.value)}>
            <option value="goat">GOAT</option>
            {shapeNames.map(shape => <option key={shape}>{shape}</option>)}
          </select>
          <select aria-label="Preview activity" value={previewState} onChange={e => setPreviewState(e.target.value as FaceGalleryState)}>
            {states.map(({ label, state }) => <option key={state} value={state}>{label}</option>)}
          </select>
        </div>
      </div>
    </header>
    <Section title="Shapes" description="A member bot's body is the only thing that changes shape; the eyes sit where the shape puts them."><div style={{ display: "flex", gap: 8 }}>{shapeNames.map(shape => <Item key={shape} label={shape}>{renderFace({ shape, color: DEFAULT_FACE.color, main: false }, 56, "idle")}</Item>)}</div></Section>
    <Section title="Colors" description="Zinc is the default. Red is not offered: blue means “needs you”."><div style={{ display: "flex", gap: 8 }}>{colorNames.map((color, i) => { const shape = shapeNames[i % shapeNames.length] ?? shapeNames[0]; return shape === undefined ? null : <Item key={color} label={COLORS[color].label}>{renderFace({ shape, color, main: false }, 56, "idle")}</Item>; })}</div></Section>
    <Section title="States" description="GOAT 1's states, the same for every bot: reading looks up, working spins through orbit trails, and finishing a run triggers a bounce. A waiting face carries the blue dot."><div style={{ display: "flex", flexDirection: "column", gap: 16 }}>{[goat, { shape: "squircle", color: "ember", main: false }].map((face) => <div key={face.shape} style={{ display: "flex", gap: 16 }}>{states.map(({ label, state }) => <Item key={state} label={label} width={96}>{renderFace(face, 64, state)}</Item>)}</div>)}</div></Section>
    <Section title="Sizes" description="Reads from 64px down to 16px."><div style={{ display: "flex", alignItems: "end", gap: 18 }}>{[64, 44, 32, 24, 16].map(size => <Item key={size} width={size} label={String(size)}>{renderFace(goat, size, "idle")}</Item>)}{[64, 32, 16].map(size => <Item key={"m" + size} width={size} label={String(size)}>{renderFace({ ...DEFAULT_FACE, main: false }, size, "idle")}</Item>)}</div></Section>
  </main>;
}
