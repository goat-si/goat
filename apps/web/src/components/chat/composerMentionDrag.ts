import { serializeComposerFileLink } from "@goat2/shared/composerTrigger";

export const COMPOSER_MENTION_DRAG_TYPE = "application/x-goat2-composer-mention";


export function composerMentionFromTreePath(treePath: string): string | null {
  const relativePath = treePath.replace(/\/+$/, "");
  if (relativePath.length === 0) {
    return null;
  }
  return serializeComposerFileLink(relativePath);
}

