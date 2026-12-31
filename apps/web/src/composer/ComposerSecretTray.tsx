// Everything the composer shows about secrets, above the editor: text that waits because it holds a key, a warning after a
// key was sent, and the Add secret dialog.
import { lazy, Suspense } from "react";
import { useWebT } from "../i18n/index.ts";
import { CircleAlertIcon } from "../components/solar";
import { Button } from "../components/ui/button";
import { ComposerSecretShieldBar } from "./ComposerSecretShieldBar.tsx";
import type { SecretDestination } from "./composerSecretScope.ts";
import type { ShieldRelease } from "./composerSecretShield.ts";
import { dismissSentSecretNotice, useAddSecretDialogOpen, useSentSecretNotice } from "./composerSecretUi.ts";

// Opens on a command, so the composer's first frame does not carry it.
const ComposerAddSecretDialog = lazy(() => import("./ComposerAddSecretDialog.tsx").then((module) => ({ default: module.ComposerAddSecretDialog })));

export interface ComposerSecretTrayProps {
  readonly scopeKey: string;
  readonly disabled: boolean;
  readonly destination: SecretDestination;
  readonly onInsertText: ShieldRelease;
}

export function ComposerSecretTray({ scopeKey, disabled, destination, onInsertText }: ComposerSecretTrayProps) {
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
      <ComposerSecretShieldBar scopeKey={scopeKey} disabled={disabled} destination={destination} onInsertText={onInsertText} />
      {adding ? (
        <Suspense fallback={null}>
          <ComposerAddSecretDialog scopeKey={scopeKey} onInsertText={onInsertText} />
        </Suspense>
      ) : null}
    </>
  );
}
