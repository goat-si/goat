// Before signing out of the last computer that can approve others, or of the main Hub: says what that would block and
// offers the replacement first. Signing out anyway stays possible.
import { RecoveryDialog, DIALOG_TEXT } from "../auth/RecoveryDialog.tsx";
import { useWebT } from "../i18n/index.ts";

export interface LastApproverSignOutDialogProps {
  readonly isHub: boolean;
  readonly isLastApprover: boolean;
  readonly onReplace: () => void;
  readonly onSignOut: () => void;
  readonly onClose: () => void;
}

export function LastApproverSignOutDialog({ isHub, isLastApprover, onReplace, onSignOut, onClose }: LastApproverSignOutDialogProps) {
  const webT = useWebT();
  return (
    <RecoveryDialog
      name="sign-out-guard"
      title={webT("settings.account.recovery.guardTitle")}
      onClose={onClose}
      footer={
        <>
          <button type="button" className="goat2-modal-btn" data-variant="danger" data-sign-out-anyway="" onClick={onSignOut}>
            {webT("settings.account.recovery.guardAnyway")}
          </button>
          <button type="button" className="goat2-modal-btn" data-variant="primary" data-sign-out-replace="" onClick={onReplace}>
            {webT("settings.account.recovery.replaceAction")}
          </button>
        </>
      }
    >
      {isLastApprover ? <p data-sign-out-reason="approver" style={DIALOG_TEXT}>{webT("settings.account.recovery.guardApprover")}</p> : null}
      {isHub ? <p data-sign-out-reason="hub" style={DIALOG_TEXT}>{webT("settings.account.recovery.guardHub")}</p> : null}
    </RecoveryDialog>
  );
}
