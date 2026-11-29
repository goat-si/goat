// Seam (lane F, wp7 / message markdown): replaces v1 apps/web/src/components/chat/UserMessageContextChips.tsx @916b5cc. GOAT 2 user messages carry no composer context references yet.
// Listed in docs/PROVENANCE.md (v1 bridge table).

export function UserMessageContextReferenceChip(_props: {
  readonly onExpandImage: (image: { readonly id: string }) => void;
  readonly onExpandVideo: (file: never) => void;
  readonly onOpenFile: (file: never) => void;
} & Record<string, unknown>): null {
  return null;
}
