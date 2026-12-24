// "Replace with a new computer", on the old one: keep it on and signed in, connect the new one with a sign-in or this
// invite code, and choose there whether the Hub moves too.
import { useState } from "react";
import { DIALOG_ALERT, DIALOG_NOTE, DIALOG_TEXT, RecoveryDialog } from "../auth/RecoveryDialog.tsx";
import { formatMoment } from "../auth/recoveryTime.ts";
import { writeClipboardText } from "../bot-home/useCopyFeedback.ts";
import { QRCodeSvg } from "../components/ui/qr-code.tsx";
import { useDeadlinePassed } from "../hooks/useDeadline.ts";
import { HostErrorText } from "../i18n/HostErrorText.tsx";
import { useWebLocale, useWebT } from "../i18n/index.ts";
import type { ReplaceWizard } from "./useReplaceWizard.ts";

export function ReplaceComputerWizardModal({ wizard }: { readonly wizard: ReplaceWizard }) {
  const webT = useWebT();
  const locale = useWebLocale();
  const [copy, setCopy] = useState<{ readonly token: string; readonly ok: boolean } | null>(null);
  const { invite } = wizard;
  const expiresAtMs = invite ? Date.parse(invite.expiresAt) : Number.NaN;
  const expired = useDeadlinePassed(Number.isNaN(expiresAtMs) ? null : expiresAtMs);
  if (!wizard.isOpen) return null;

  const usable = invite !== null && !expired ? invite : null;
  const copied = usable !== null && copy?.token === usable.token ? copy.ok : null;
  const copyToken = (token: string) => {
    void writeClipboardText(token).then(
      () => setCopy({ token, ok: true }),
      () => setCopy({ token, ok: false }),
    );
  };
  return (
    <RecoveryDialog
      name="replace-computer"
      title={webT("settings.account.recovery.replaceAction")}
      onClose={wizard.close}
      footer={
        <button type="button" className="goat2-modal-btn" data-replace-wizard-done="" onClick={wizard.close}>
          {webT("fleet.add.done")}
        </button>
      }
    >
      <ol style={{ ...DIALOG_TEXT, paddingLeft: 20, display: "flex", flexDirection: "column", gap: 8 }}>
        <li>{webT("settings.account.recovery.wizKeep")}</li>
        <li>{webT("settings.account.recovery.wizSignIn")}</li>
        {wizard.canInvite ? <li>{webT("settings.account.recovery.wizApprove")}</li> : null}
        <li>{webT("settings.account.recovery.wizHub", { option: webT("authGate.recovery.makeHub") })}</li>
      </ol>

      {!wizard.canInvite ? <p data-replace-wizard-no-invite="" style={DIALOG_NOTE}>{webT("settings.account.recovery.wizNoInvite")}</p> : null}
      {wizard.busy ? <p role="status" style={DIALOG_NOTE}>{webT("fleet.add.pen.generatingInvite")}</p> : null}
      {wizard.error !== null ? (
        <p role="alert" data-replace-wizard-error="" style={DIALOG_ALERT}><HostErrorText message={wizard.error} /></p>
      ) : null}

      {usable !== null ? (
        <div style={{ display: "flex", gap: 16, alignItems: "flex-start", flexWrap: "wrap" }}>
          <div data-replace-wizard-qr="" style={{ padding: 8, borderRadius: "max(1px, calc(var(--radius-control) - 2px))", backgroundColor: "white", lineHeight: 0, border: "1px solid var(--goat2-border)" }}>
            <QRCodeSvg value={usable.token} size={132} level="M" marginSize={1} title={webT("settings.account.recovery.wizQr")} />
          </div>
          <div style={{ flex: "1 1 200px", minWidth: 0, display: "flex", flexDirection: "column", gap: 8 }}>
            <span style={DIALOG_NOTE}>{webT("authGate.recovery.inviteLabel")}</span>
            <code data-replace-wizard-token="" style={{ fontFamily: "var(--font-mono)", fontSize: 12, lineHeight: "18px", color: DIALOG_TEXT.color, overflowWrap: "anywhere", userSelect: "all" }}>
              {usable.token}
            </code>
            {Number.isNaN(expiresAtMs) ? null : (
              <span style={DIALOG_NOTE}>{webT("settings.account.recovery.wizExpires", { time: formatMoment(expiresAtMs, locale) })}</span>
            )}
            <button type="button" className="goat2-modal-btn" data-replace-wizard-copy="" onClick={() => copyToken(usable.token)} style={{ alignSelf: "flex-start" }}>
              {webT(copied === true ? "fleet.add.copied" : "fleet.add.copy")}
            </button>
            {copied === false ? <span role="alert" style={{ ...DIALOG_NOTE, color: "var(--goat2-danger-text)" }}>{webT("settings.account.copyError")}</span> : null}
          </div>
        </div>
      ) : null}
      {usable !== null ? <p style={DIALOG_NOTE}>{webT("settings.account.recovery.wizSecret")}</p> : null}
      {wizard.canInvite && !wizard.busy ? (
        <button type="button" className="goat2-modal-btn" data-replace-wizard-renew="" onClick={wizard.renew} style={{ alignSelf: "flex-start" }}>
          {webT(usable !== null ? "fleet.add.pen.regenerateInvite" : "fleet.add.pen.generateInvite")}
        </button>
      ) : null}
    </RecoveryDialog>
  );
}
