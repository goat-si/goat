// Seam (lane F, wp7 / message markdown): replaces v1 apps/web/src/components/promptLinks/copyPromptLink.ts @916b5cc. No prompt links in GOAT 2 (v1 returns null when it cannot build one).
// Listed in docs/PROVENANCE.md (v1 bridge table).
export function promptLinkFor(_prompt: string, _context?: unknown): string | null {
  return null;
}
