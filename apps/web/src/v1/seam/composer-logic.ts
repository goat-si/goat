// Seam (P3-T wp5b) for v1 apps/web/src/composer-logic.ts @916b5ccc1b2: the lifted composerSideChatPresentation.ts reads only
// isStandaloneForkCommand (composer-logic.ts:354-356, verbatim); v1's mention, skill and slash-menu logic belongs to the composer lift.
// Listed in docs/PROVENANCE.md (v1 bridge table).
export function isStandaloneForkCommand(text: string): boolean {
  return /^\/fork\s*$/i.test(text.trim());
}

export function isStandaloneClearCommand(text: string): boolean {
  return /^\/clear\s*$/i.test(text.trim());
}

// GOAT 1 composer-logic.ts:344-352 @ 916b5ccc1b2.
export function parseStandaloneComposerSlashCommand(text: string): "plan" | "default" | null {
  const match = /^\/(plan|default)\s*$/i.exec(text.trim());
  if (!match) return null;
  return match[1]?.toLowerCase() === "plan" ? "plan" : "default";
}
