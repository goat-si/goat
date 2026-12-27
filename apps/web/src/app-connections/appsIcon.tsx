// App Connections entry glyph: 24-unit grid, 1.75 stroke, currentColor (DESIGN.md ICON-SYSTEM-01).
// Kept separate from the dialog-only icons so the first-frame Bot Home button pulls only this SVG.
export const AppsIcon = ({ size = 16 }: { readonly size?: number }) => (
  <svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth={1.75} strokeLinecap="round" strokeLinejoin="round" aria-hidden="true" focusable="false" style={{ display: "block", flexShrink: 0 }}>
    <rect x="4" y="4" width="6.5" height="6.5" rx="1.75" />
    <rect x="13.5" y="4" width="6.5" height="6.5" rx="1.75" />
    <rect x="4" y="13.5" width="6.5" height="6.5" rx="1.75" />
    <rect x="13.5" y="13.5" width="6.5" height="6.5" rx="1.75" />
  </svg>
);
