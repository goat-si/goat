// Seam (lane F, wp7 / message markdown): replaces v1 apps/web/src/hooks/useTheme.ts @916b5cc. GOAT 2 draws in light only (v1 .dark variants never activate in the scoped CSS).
// Listed in docs/PROVENANCE.md (v1 bridge table).
export function useRenderedAppearance(): "light" | "dark" {
  return "light";
}
