// Ported from GOAT v1 apps/web/src/components/ConfirmDialogHost.tsx (goat 916b5ccc1b2, MIT; docs/PROVENANCE.md).
// Mounted once at app root inside V1AppRootOverlay so dialogs render inside [data-v1] with lifted AlertDialog.
import { useSyncExternalStore } from "react";

import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogClose,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogPopup,
  AlertDialogTitle,
} from "./components/ui/alert-dialog";
import { Button } from "./components/ui/button";
import { useWebT, webT } from "./i18n/index.ts";
import {
  completeConfirmDialogClose,
  readConfirmDialogState,
  respondToConfirmDialog,
  subscribeConfirmDialogHost,
} from "./confirmDialog";

export type ConfirmationCopy = {
  readonly title: string;
  readonly description: string | null;
};

export function resolveConfirmDialogCopy(message: string): ConfirmationCopy {
  const normalizedMessage = message.trim();
  const lines = normalizedMessage.split("\n");
  const questionLineIndex = lines.findIndex((line) => /[?？]$/.test(line.trim()));
  const questionLine = questionLineIndex >= 0 ? lines[questionLineIndex] : undefined;
  if (questionLine !== undefined) {
    const title = questionLine.trim();
    const description = lines
      .filter((_, index) => index !== questionLineIndex)
      .join("\n")
      .trim();
    return { title, description: description || null };
  }

  const questionMarkMatch = /[?？]/.exec(normalizedMessage);
  if (questionMarkMatch !== null) {
    const questionMarkIndex = questionMarkMatch.index;
    return {
      title: normalizedMessage.slice(0, questionMarkIndex + 1).trim(),
      description: normalizedMessage.slice(questionMarkIndex + 1).trim() || null,
    };
  }

  return {
    title: webT("confirm.defaultTitle"),
    description: normalizedMessage || webT("confirm.defaultDescription"),
  };
}

export function ConfirmDialogHost() {
  const state = useSyncExternalStore(
    subscribeConfirmDialogHost,
    readConfirmDialogState,
    readConfirmDialogState,
  );

  const t = useWebT();
  const asked = state.status === "idle" ? undefined : state;
  const copy = resolveConfirmDialogCopy(asked?.message ?? "");
  const confirmVariant = asked?.variant ?? "default";
  const focusConfirm = asked?.initialFocus === "confirm";
  const labels = asked?.labels;
  const onCancel = () => respondToConfirmDialog(false);
  const onConfirm = () => respondToConfirmDialog(true);

  return (
    <AlertDialog
      open={state.status === "confirming"}
      onOpenChange={(open) => {
        if (!open) onCancel();
      }}
      onOpenChangeComplete={(open) => {
        if (!open) completeConfirmDialogClose();
      }}
    >
      <AlertDialogPopup backdropClassName="z-overlay" viewportClassName="z-overlay">
        <AlertDialogHeader>
          <AlertDialogTitle>{copy.title}</AlertDialogTitle>
          {copy.description ? (
            <AlertDialogDescription className="whitespace-pre-line [&:lang(ko)]:break-keep">
              {copy.description}
            </AlertDialogDescription>
          ) : null}
        </AlertDialogHeader>
        <AlertDialogFooter>
          <AlertDialogClose render={<Button variant="outline" />}>{labels?.cancel ?? t("confirmDialog.cancel")}</AlertDialogClose>
          {focusConfirm && confirmVariant === "default" ? (
            <AlertDialogAction onClick={onConfirm}>{labels?.confirm ?? t("confirmDialog.confirm")}</AlertDialogAction>
          ) : (
            <Button variant={confirmVariant} onClick={onConfirm}>
              {labels?.confirm ?? t("confirmDialog.confirm")}
            </Button>
          )}
        </AlertDialogFooter>
      </AlertDialogPopup>
    </AlertDialog>
  );
}
