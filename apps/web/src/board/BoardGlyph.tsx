// The board glyph (Cycle 06): three columns, 1.75px stroke, currentColor. Its own module with no CSS or strings, so the
// deferred right-panel tab strip and launcher can draw it without loading the lazy board chunk.

/** Board glyph: three columns, 1.75px stroke, currentColor. */
export function BoardGlyph({ size = 16, className }: { readonly size?: number; readonly className?: string }) {
  return (
    <svg aria-hidden="true" className={className} width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round">
      <rect x="3" y="4" width="18" height="16" rx="3" />
      <path d="M9 4v16M15 4v16" />
    </svg>
  );
}
