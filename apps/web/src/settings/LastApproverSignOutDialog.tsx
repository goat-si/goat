// Before signing out of the last computer that can approve others, of the main Hub or while the Hub moves, and when GOAT
// cannot tell: says what that would block and offers the replacement first. Signing out anyway stays possible.
import { RecoveryDialog, DIALOG_TEXT } from "../auth/RecoveryDialog.tsx";
import { useWebT } from "../i18n/index.ts";
import type { SignOutRisk } from "./replaceGuide.ts";

export interface LastApproverSignOutDialogProps {
  readonly risk: SignOutRisk;
  readonly onReplace: () => void;
  readonly onSignOut: () => void;
  readonly onClose: () => void;
}

export function LastApproverSignOutDialog({ risk, onReplace, onSignOut, onClose }: LastApproverSignOutDialogProps) {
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
      {risk.approver === "last" ? <p data-sign-out-reason="approver" style={DIALOG_TEXT}>{webT("settings.account.recovery.guardApprover")}</p> : null}
      {risk.approver === "unknown" ? <p data-sign-out-reason="unknown" style={DIALOG_TEXT}>{webT("settings.account.recovery.guardUnknown")}</p> : null}
      {risk.hub === "here" ? <p data-sign-out-reason="hub" style={DIALOG_TEXT}>{webT("settings.account.recovery.guardHub")}</p> : null}
      {risk.hub === "moving" ? <p data-sign-out-reason="moving" style={DIALOG_TEXT}>{webT("settings.account.recovery.guideMoving")}</p> : null}
      {risk.hub === "unconfirmed" ? <p data-sign-out-reason="unconfirmed" style={DIALOG_TEXT}>{webT("settings.account.recovery.guideHubUnseen")}</p> : null}
      {risk.record === "needs_this" && risk.hub !== "here" ? <p data-sign-out-reason="record" style={DIALOG_TEXT}>{webT("settings.account.recovery.guardRecord")}</p> : null}
      {risk.record === "unhealthy" && (risk.hub === "elsewhere" || risk.hub === "none") ? <p data-sign-out-reason="record-unhealthy" style={DIALOG_TEXT}>{webT("settings.account.recovery.guardRecordUnhealthy")}</p> : null}
      <p style={DIALOG_TEXT}>{webT("settings.account.recovery.guardAdvice", { action: webT("settings.account.recovery.replaceAction") })}</p>
    </RecoveryDialog>
  );
}
