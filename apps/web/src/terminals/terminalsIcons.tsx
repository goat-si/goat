// Terminals workspace glyphs: 1.75px stroke, currentColor, monochrome (DESIGN.md ICON-SYSTEM-01).
const base = { fill: "none", stroke: "currentColor", strokeWidth: 1.75, strokeLinecap: "round", strokeLinejoin: "round" } as const;

export function PlusGlyph({ size = 14 }: { readonly size?: number }) {
  return <svg aria-hidden="true" width={size} height={size} viewBox="0 0 16 16" {...base}><path d="M8 3.5v9M3.5 8h9" /></svg>;
}

export function SplitRightGlyph({ size = 14 }: { readonly size?: number }) {
  return <svg aria-hidden="true" width={size} height={size} viewBox="0 0 16 16" {...base}><rect x="2" y="2.75" width="12" height="10.5" rx="2" /><path d="M8 2.75v10.5" /></svg>;
}

export function SplitDownGlyph({ size = 14 }: { readonly size?: number }) {
  return <svg aria-hidden="true" width={size} height={size} viewBox="0 0 16 16" {...base}><rect x="2" y="2.75" width="12" height="10.5" rx="2" /><path d="M2 8h12" /></svg>;
}

export function ZoomGlyph({ zoomed, size = 14 }: { readonly zoomed: boolean; readonly size?: number }) {
  return zoomed
    ? <svg aria-hidden="true" width={size} height={size} viewBox="0 0 16 16" {...base}><path d="M6.5 2.5v4h-4M9.5 13.5v-4h4M6.5 6.5 2.5 2.5M9.5 9.5l4 4" /></svg>
    : <svg aria-hidden="true" width={size} height={size} viewBox="0 0 16 16" {...base}><path d="M2.5 6.5v-4h4M13.5 9.5v4h-4M2.5 2.5l4 4M13.5 13.5l-4-4" /></svg>;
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
