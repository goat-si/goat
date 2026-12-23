// Signing one account out when the provider has several: says that only this account changes, and offers the two real
// choices, sign out (the account stays in the list) or delete (the host also removes the folder it made for it).
import "../i18n/groups/providers.ts";
import { useRef } from "react";
import { AlertDialog, AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogPopup, AlertDialogTitle } from "../components/ui/alert-dialog.tsx";
import { Button as DialogButton } from "../components/ui/button.tsx";
import { useWebT } from "../i18n/index.ts";
import { ErrorLine } from "./ui.tsx";

export function AccountLogoutConfirm({ account, provider, busy, error, onSignOut, onDelete, onClose }: {
  readonly account: string;
  readonly provider: string;
  readonly busy: boolean;
  readonly error: string | null;
  readonly onSignOut: () => void;
  /** Null for the built-in account, which the host never deletes. */
  readonly onDelete: (() => void) | null;
  readonly onClose: () => void;
}) {
  const t = useWebT();
  const cancel = useRef<HTMLButtonElement>(null);
  return (
    <AlertDialog open onOpenChange={(open) => { if (!open && !busy) onClose(); }}>
      <AlertDialogPopup initialFocus={cancel} className="max-w-md" data-account-logout="">
        <AlertDialogHeader>
          <AlertDialogTitle>{t("providers.account.logoutTitle", { account })}</AlertDialogTitle>
          <AlertDialogDescription>{t("providers.account.logoutBody", { account, provider })}</AlertDialogDescription>
          <ul data-account-logout-choices="">
            <li>{t("providers.account.logoutKeeps")}</li>
            {onDelete ? <li>{t("providers.account.deleteNote")}</li> : null}
          </ul>
          <ErrorLine error={error} />
        </AlertDialogHeader>
        <AlertDialogFooter>
          <DialogButton ref={cancel} type="button" variant="outline" disabled={busy} onClick={onClose}>{t("providers.action.cancel")}</DialogButton>
          {onDelete ? <DialogButton type="button" variant="destructive-outline" disabled={busy} onClick={onDelete}>{t("providers.detail.deleteAccount")}</DialogButton> : null}
          <DialogButton type="button" disabled={busy} onClick={onSignOut}>{t("providers.auth.signOut")}</DialogButton>
        </AlertDialogFooter>
      </AlertDialogPopup>
    </AlertDialog>
  );
}
