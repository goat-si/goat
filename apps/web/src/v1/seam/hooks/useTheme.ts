// Seam (lane F, wp7 / message markdown): replaces v1 apps/web/src/hooks/useTheme.ts @916b5cc. GOAT 2 draws in light only (v1 .dark variants never activate in the scoped CSS).
// Listed in docs/PROVENANCE.md (v1 bridge table).
export function useRenderedAppearance(): "light" | "dark" {
  return "light";
}

// P3-W (lifted RightPanelTabs.tsx reads resolvedTheme for file tab icons): light only, as above.
// P3-F (lifted FontViewer reads themeHalves for its sample colours): no custom theme halves in GOAT 2.
export function useTheme(): {
  readonly theme: "light";
  readonly resolvedTheme: "light" | "dark";
  readonly themeHalves: null;
} {
  return { theme: "light", resolvedTheme: "light", themeHalves: null };
}

// P3-D (lifted DiffWorkerPoolProvider.tsx follows the rendered appearance): light only, as above; it never changes.
export function getRenderedAppearance(): "light" | "dark" {
  return "light";
}

export function subscribeRenderedAppearance(_listener: () => void): () => void {
  return () => {};
}
