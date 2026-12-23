// Everything the composer shows about secrets, above the editor: pasted keys, a warning after a key was sent, and the
// Add secret dialog.
import { useWebT } from "../i18n/index.ts";
import { CircleAlertIcon } from "../components/solar";
import { Button } from "../components/ui/button";
import { ComposerAddSecretDialog } from "./ComposerAddSecretDialog.tsx";
import { ComposerSecretChipStrip } from "./ComposerSecretChipStrip.tsx";
import type { PlaceholderReplacer } from "./composerSecretStore.ts";
import { dismissSentSecretNotice, useSentSecretNotice } from "./composerSecretUi.ts";

export function ComposerSecretTray({
  scopeKey,
  disabled,
  onReplacePlaceholder,
  onInsertText,
}: {
  readonly scopeKey: string;
  readonly disabled: boolean;
  readonly onReplacePlaceholder: PlaceholderReplacer;
  readonly onInsertText: (text: string) => void;
}) {
  const t = useWebT();
  const notice = useSentSecretNotice(scopeKey);
  return (
    <>
      {notice !== null ? (
        <div role="alert" data-sent-secret-notice="true" className="mb-2 flex items-start gap-2 text-xs text-foreground">
          <CircleAlertIcon className="mt-0.5 size-3.5 shrink-0 text-destructive" aria-hidden="true" />
          <p className="min-w-0 flex-1">
            {notice.providers.length > 0
              ? t("composer.sentSecretNoticeProvider", { provider: notice.providers.join(", ") })
              : t("composer.sentSecretNotice")}
          </p>
          <Button type="button" size="micro" variant="ghost-muted" onClick={() => dismissSentSecretNotice(scopeKey)}>
            {t("composer.sentSecretDismiss")}
          </Button>
        </div>
      ) : null}
      <ComposerSecretChipStrip scopeKey={scopeKey} disabled={disabled} onReplacePlaceholder={onReplacePlaceholder} />
      <ComposerAddSecretDialog scopeKey={scopeKey} onInsertText={onInsertText} />
    </>
  );
}
