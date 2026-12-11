// Seam (lane F, wp8 / thread sidebar): replaces v1 apps/web/src/lib/discardComposerDraft.ts @916b5cc. GOAT 2 rows never show v1's unsent-draft state (no v1 composer draft store), so there is nothing to discard.
// Listed in docs/PROVENANCE.md (v1 bridge table).
export function discardComposerDraft(..._args: ReadonlyArray<unknown>): void {}
