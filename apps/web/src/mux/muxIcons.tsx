// Multiplexer glyphs: 1.75px stroke, currentColor, monochrome (DESIGN.md ICON-SYSTEM-01).
const base = { fill: "none", stroke: "currentColor", strokeWidth: 1.75, strokeLinecap: "round", strokeLinejoin: "round" } as const;

export function TerminalGlyph({ size = 16 }: { readonly size?: number }) {
  return <svg aria-hidden="true" width={size} height={size} viewBox="0 0 16 16" {...base}><path d="M3.5 5l3 3-3 3" /><path d="M8.5 11.5h4" /></svg>;
}

export function CloseGlyph({ size = 12 }: { readonly size?: number }) {
  return <svg aria-hidden="true" width={size} height={size} viewBox="0 0 12 12" {...base}><path d="M3 3l6 6M9 3l-6 6" /></svg>;
}

export function SpaceGlyph({ size = 14 }: { readonly size?: number }) {
  return <svg aria-hidden="true" width={size} height={size} viewBox="0 0 14 14" {...base}><rect x="1.75" y="2.25" width="10.5" height="9.5" rx="2" /><path d="M7 2.25v9.5" /></svg>;
}

export function ChevronGlyph({ open, size = 12 }: { readonly open: boolean; readonly size?: number }) {
  return <svg aria-hidden="true" width={size} height={size} viewBox="0 0 12 12" {...base} style={{ transform: open ? "rotate(90deg)" : undefined }}><path d="M4.5 2.5L8 6l-3.5 3.5" /></svg>;
}

