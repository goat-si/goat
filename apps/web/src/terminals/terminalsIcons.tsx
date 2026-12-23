// Terminals workspace glyphs: 1.75px stroke, currentColor, monochrome (DESIGN.md ICON-SYSTEM-01).
const base = { fill: "none", stroke: "currentColor", strokeWidth: 1.75, strokeLinecap: "round", strokeLinejoin: "round" } as const;

export function PlusGlyph({ size = 14 }: { readonly size?: number }) {
  return <svg aria-hidden="true" width={size} height={size} viewBox="0 0 16 16" {...base}><path d="M8 3.5v9M3.5 8h9" /></svg>;
}

export function ChatGlyph({ size = 14 }: { readonly size?: number }) {
  return <svg aria-hidden="true" width={size} height={size} viewBox="0 0 16 16" {...base}><path d="M3 3.5h10a1 1 0 0 1 1 1v6a1 1 0 0 1-1 1H7l-3 2.5v-2.5H3a1 1 0 0 1-1-1v-6a1 1 0 0 1 1-1z" /></svg>;
}

export function SearchGlyph({ size = 14 }: { readonly size?: number }) {
  return <svg aria-hidden="true" width={size} height={size} viewBox="0 0 16 16" {...base}><circle cx="7" cy="7" r="4.5" /><path d="m10.5 10.5 3 3" /></svg>;
}

export function FolderGlyph({ size = 14 }: { readonly size?: number }) {
  return <svg aria-hidden="true" width={size} height={size} viewBox="0 0 16 16" {...base}><path d="M2 4.5a1 1 0 0 1 1-1h3l1.5 1.5H13a1 1 0 0 1 1 1V12a1 1 0 0 1-1 1H3a1 1 0 0 1-1-1z" /></svg>;
}

export function FitGlyph({ size = 12 }: { readonly size?: number }) {
  return <svg aria-hidden="true" width={size} height={size} viewBox="0 0 16 16" {...base}><path d="M5.5 2.5h-3v3M10.5 2.5h3v3M5.5 13.5h-3v-3M10.5 13.5h3v-3" /></svg>;
}
