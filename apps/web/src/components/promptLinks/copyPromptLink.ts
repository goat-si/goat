// Seam (lane F, wp7 / message markdown, G20 CommandPalette): replaces v1 apps/web/src/components/promptLinks/copyPromptLink.ts @916b5ccc1b2.
// No prompt links in GOAT 2 (v1 returns null when it cannot build one).
// Listed in docs/PROVENANCE.md (v1 bridge table).
export function promptLinkFor(_prompt: string, _context?: unknown): string | null {
  return null;
}

export function composerPromptLink(_input: unknown): string | null {
  return null;
}

export async function copyPromptLink(_link: string): Promise<void> {}

export function promptLinkRepositoryOf(_project: unknown): string | null {
  return null;
}
