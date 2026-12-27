// Mounts the secret tray while it has something to show. Pasted keys, the notice about a sent key and the Add secret dialog live
// in memory only, so no first frame has any of them and the tray's chunk loads later (deferredComposerSecretTray.ts).
import type { ComposerSecretTrayProps } from "./ComposerSecretTray.tsx";
import { useIsolatedSecretChips } from "./composerSecretStore.ts";
import { useAddSecretDialogOpen, useSentSecretNotice } from "./composerSecretUi.ts";
import { DeferredComposerSecretTray } from "./deferredComposerSecretTray.ts";

export function ComposerSecretTraySlot(props: ComposerSecretTrayProps) {
  const chips = useIsolatedSecretChips(props.scopeKey);
  const notice = useSentSecretNotice(props.scopeKey);
  const adding = useAddSecretDialogOpen(props.scopeKey);
  return chips.length > 0 || notice !== null || adding ? <DeferredComposerSecretTray {...props} /> : null;
}
