// Everything the composer shows about secrets, above the editor: pasted keys, a warning after a key was sent, and the
// Add secret dialog.
import { lazy, Suspense } from "react";
import { useWebT } from "../i18n/index.ts";
import { CircleAlertIcon } from "../components/solar";
import { Button } from "../components/ui/button";
import { ComposerSecretChipStrip } from "./ComposerSecretChipStrip.tsx";
import type { PlaceholderReplacer } from "./composerSecretStore.ts";
import { dismissSentSecretNotice, useAddSecretDialogOpen, useSentSecretNotice } from "./composerSecretUi.ts";

// Opens on a command, so the composer's first frame does not carry it.
const ComposerAddSecretDialog = lazy(() => import("./ComposerAddSecretDialog.tsx").then((module) => ({ default: module.ComposerAddSecretDialog })));

export interface ComposerSecretTrayProps {
  readonly scopeKey: string;
  readonly disabled: boolean;
  readonly onReplacePlaceholder: PlaceholderReplacer;
  readonly onInsertText: (text: string) => void;
}

export function ComposerSecretTray({
  scopeKey,
  disabled,
  onReplacePlaceholder,
  onInsertText,
}: ComposerSecretTrayProps) {
  const t = useWebT();
  const notice = useSentSecretNotice(scopeKey);
  const adding = useAddSecretDialogOpen(scopeKey);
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
      {adding ? (
        <Suspense fallback={null}>
          <ComposerAddSecretDialog scopeKey={scopeKey} onInsertText={onInsertText} />
        </Suspense>
      ) : null}
    </>
  );
}
