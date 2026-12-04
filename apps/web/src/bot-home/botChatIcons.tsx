// Small neutral line icons for the bot chat polish (currentColor, decorative: the buttons carry the names).
const SVG = { width: 14, height: 14, viewBox: "0 0 24 24", fill: "none", stroke: "currentColor", strokeWidth: 2, strokeLinecap: "round", strokeLinejoin: "round", "aria-hidden": true, focusable: false } as const;

export function CopyGlyph() {
  return <svg {...SVG}><rect x="9" y="9" width="11" height="11" rx="2" /><path d="M5 15V6a2 2 0 0 1 2-2h8" /></svg>;
}

export function CheckGlyph() {
  return <svg {...SVG}><path d="M5 12.5l4.5 4.5L19 7.5" /></svg>;
}

export function ReplyGlyph() {
  return <svg {...SVG}><path d="M10 8L5 12.5 10 17" /><path d="M5 12.5h9a5 5 0 0 1 5 5V19" /></svg>;
}

export function CloseGlyph() {
  return <svg {...SVG}><path d="M6 6l12 12M18 6L6 18" /></svg>;
}

export function ArrowDownGlyph() {
  return <svg {...SVG}><path d="M12 5v14M6 13l6 6 6-6" /></svg>;
}

export function DocumentGlyph() {
  return <svg {...SVG} width={18} height={18}><path d="M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8z" /><path d="M14 3v5h5M9 13h6M9 17h6" /></svg>;
}
