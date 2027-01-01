import { confirmWithDialogFallback, isConfirmDialogActive } from "../confirmDialog.ts";
import type { WebTranslationKey } from "../i18n/index.ts";

export function hasUnsavedSettingsDraft(): boolean {
  if (typeof document === "undefined") return false;
  for (const node of document.querySelectorAll('[data-settings-unsaved-draft="true"]')) {
    if (node.closest("[hidden], [inert]") === null) return true;
  }
  return false;
}

export function leaveSettingsWithUnsavedGuard(
  event: KeyboardEvent,
  onReturn: () => void,
  webT: (key: WebTranslationKey) => string,
): void {
  if (isConfirmDialogActive()) return;
  event.preventDefault();
  if (hasUnsavedSettingsDraft()) {
    void confirmWithDialogFallback(webT("settings.nav.unsavedEscapeConfirm"), {
      variant: "destructive",
      labels: {
        confirm: webT("settings.nav.unsavedEscapeLeave"),
        cancel: webT("settings.nav.unsavedEscapeStay"),
      },
      initialFocus: "cancel",
    }).then((confirmed) => {
      if (confirmed) onReturn();
    });
    return;
  }
  onReturn();
}
