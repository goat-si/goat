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

export function PencilGlyph({ size = 12 }: { readonly size?: number }) {
  return <svg aria-hidden="true" width={size} height={size} viewBox="0 0 12 12" {...base}><path d="M2 10l.6-2.4L8 2.2a1.1 1.1 0 0 1 1.6 0l.2.2a1.1 1.1 0 0 1 0 1.6L4.4 9.4z" /></svg>;
}

export function BellGlyph({ muted, size = 12 }: { readonly muted: boolean; readonly size?: number }) {
  return (
    <svg aria-hidden="true" width={size} height={size} viewBox="0 0 12 12" {...base}>
      <path d="M3 8.5V5.5a3 3 0 0 1 6 0v3l.8 1H2.2z" /><path d="M5 10.5h2" />
      {muted ? <path d="M1.5 1.5l9 9" /> : null}
    </svg>
  );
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

export function EqualizeGlyph({ size = 14 }: { readonly size?: number }) {
  return <svg aria-hidden="true" width={size} height={size} viewBox="0 0 16 16" {...base}><path d="M8 2.75v10.5M2.5 8h2.75M4 6.25 5.75 8 4 9.75M13.5 8h-2.75M12 6.25 10.25 8 12 9.75" /></svg>;
}

export function MoreGlyph({ size = 14 }: { readonly size?: number }) {
  return <svg aria-hidden="true" width={size} height={size} viewBox="0 0 16 16" fill="currentColor"><circle cx="3.25" cy="8" r="1.25" /><circle cx="8" cy="8" r="1.25" /><circle cx="12.75" cy="8" r="1.25" /></svg>;
}
