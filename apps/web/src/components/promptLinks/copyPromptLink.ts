// Prompt links are unsupported, so link builders return null.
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
