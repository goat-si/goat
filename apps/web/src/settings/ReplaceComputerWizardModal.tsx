// "Replace with a new computer", on the old one: connect the new computer, move the Hub to it, sign out here. Each step
// follows the fleet, so the guide says what is done, what runs and when signing out is safe. A request to connect is
// answered inside the guide (approvalSlot.ts).
import { useId, useState, type ReactNode } from "react";
import { evaluateWebHubCandidate } from "@goat2/client";
import type { FleetMachine } from "@goat2/contracts-rs";
import { DIALOG_ALERT, DIALOG_NOTE, DIALOG_TEXT, RecoveryDialog } from "../auth/RecoveryDialog.tsx";
import { formatMoment } from "../auth/recoveryTime.ts";
import { writeClipboardText } from "../bot-home/useCopyFeedback.ts";
import { QRCodeSvg } from "../components/ui/qr-code.tsx";
import { resolveLiveFleetHubCallbacks } from "../fleet/fleetControlClient.ts";
import { useDeadlinePassed } from "../hooks/useDeadline.ts";
import { HostErrorText } from "../i18n/HostErrorText.tsx";
import { useWebLocale, useWebT } from "../i18n/index.ts";
import { approvalSlotRef } from "../onboarding/approvalSlot.ts";
import { CheckIcon } from "../solarEntry.ts";
import { hubDisabledReasonText } from "./machines/HubRoleControls.tsx";
import { replaceGuide, type FleetView, type ReplaceGuide } from "./replaceGuide.ts";
import type { ReplaceWizard } from "./useReplaceWizard.ts";

export interface ReplaceComputerWizardModalProps {
  readonly wizard: ReplaceWizard;
  readonly view: FleetView;
  /** Signs out of this computer, with its own question first. */
  readonly onSignOut: (() => void) | undefined;
}

export function ReplaceComputerWizardModal(props: ReplaceComputerWizardModalProps) {
  return props.wizard.isOpen ? <Guide {...props} /> : null;
}

const STACK = { display: "flex", flexDirection: "column", gap: 8 } as const;
const nameOf = (machine: FleetMachine): string => machine.status.machine.name;

function Guide({ wizard, view, onSignOut }: ReplaceComputerWizardModalProps) {
  const webT = useWebT();
  const guide = replaceGuide(view, wizard.known, wizard.picked);
  const { target, others, hub, confirmed } = guide;
  const moved = hub === "target" || hub === "third" || hub === "none";
  const selectId = useId();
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
      <div>
        {guide.canSignOut ? null : <p data-guide-keep="" style={DIALOG_TEXT}>{webT("settings.account.recovery.wizKeep")}</p>}
        <div ref={approvalSlotRef} data-approval-slot="" />
      </div>
      <ol style={{ listStyle: "none", margin: 0, padding: 0, display: "flex", flexDirection: "column", gap: 18 }}>
        <Step id="connect" number={1} done={confirmed} current={!confirmed} title={webT("settings.account.recovery.guideConnect")}>
          {target !== null ? (
            <p role="status" data-guide-target={target.status.machine.nodeId} style={DIALOG_NOTE}>{webT(confirmed ? "settings.account.recovery.guideConnected" : "settings.account.recovery.guideAlready", { machine: nameOf(target) })}</p>
          ) : null}
          {guide.away !== null ? <p role="status" data-guide-away="" style={DIALOG_NOTE}>{webT("settings.account.recovery.guideAway", { machine: guide.away })}</p> : null}
          {others.length > 1 || (guide.away !== null && others.length > 0) ? (
            <div style={{ ...STACK, gap: 4 }}>
              <label htmlFor={selectId} style={DIALOG_NOTE}>{webT("settings.account.recovery.guideWhich")}</label>
              <select id={selectId} className="goat2-modal-select" data-guide-which="" value={target?.status.machine.nodeId ?? ""} onChange={(event) => wizard.pick(event.target.value)}>
                {target === null ? <option value="" disabled /> : null}
                {others.map((m) => <option key={m.status.machine.nodeId} value={m.status.machine.nodeId}>{nameOf(m)}</option>)}
              </select>
            </div>
          ) : null}
          {guide.joinedNow ? null : <ConnectHelp wizard={wizard} />}
        </Step>
        <Step id="hub" number={2} done={moved && confirmed} current={confirmed && !moved} title={webT("settings.account.recovery.guideHub")}>
          <HubStep guide={guide} view={view} onChoose={wizard.pick} />
        </Step>
        <Step id="sign-out" number={3} done={false} current={guide.canSignOut && confirmed} title={webT("settings.account.recovery.guideSignOut")}>
          <p style={DIALOG_NOTE}>{guide.canSignOut && target !== null ? webT("settings.account.recovery.guideSignOutReady", { machine: nameOf(target) }) : webT("settings.account.recovery.guideSignOutWait")}</p>
          {guide.canSignOut && onSignOut !== undefined ? (
            <button type="button" className="goat2-modal-btn" data-variant="danger" data-guide-sign-out="" onClick={onSignOut} style={{ alignSelf: "flex-start" }}>
              {webT("settings.account.signOutAction")}
            </button>
          ) : null}
        </Step>
      </ol>
    </RecoveryDialog>
  );
}

function Step({ id, number, done, current, title, children }: { readonly id: string; readonly number: number; readonly done: boolean; readonly current: boolean; readonly title: string; readonly children: ReactNode }) {
  return (
    <li data-guide-step={id} data-state={done ? "done" : current ? "current" : "next"} aria-current={current ? "step" : undefined} style={{ display: "flex", gap: 10, alignItems: "flex-start" }}>
      <span
        aria-hidden="true"
        style={{
          width: 20, height: 20, flexShrink: 0, boxSizing: "border-box", display: "inline-flex", alignItems: "center", justifyContent: "center", borderRadius: "50%",
          fontSize: 12, fontVariantNumeric: "tabular-nums", color: current || done ? DIALOG_TEXT.color : DIALOG_NOTE.color,
          border: "1px solid " + (current ? "currentColor" : "var(--goat2-border-strong)"),
        }}
      >
        {done ? <CheckIcon size={12} /> : number}
      </span>
      <div style={{ ...STACK, flex: 1, minWidth: 0 }}>
        <h3 style={{ ...DIALOG_TEXT, fontWeight: current ? 600 : 500 }}>{title}</h3>
        {children}
      </div>
    </li>
  );
}

/** Moving the Hub from here, with the fleet's own confirmed switch and its own reasons when it cannot. */
function HubStep({ guide, view, onChoose }: { readonly guide: ReplaceGuide; readonly view: FleetView; readonly onChoose: (nodeId: string) => void }) {
  const webT = useWebT();
  const [busy, setBusy] = useState(false);
  const [asked, setAsked] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const { target, hub } = guide;
  if (hub === "moving") return <p role="status" data-guide-hub="moving" style={DIALOG_NOTE}>{webT("settings.account.recovery.guideMoving")}</p>;
  if (hub === "target" || hub === "third") {
    return (
      <p role="status" data-guide-hub={hub} style={DIALOG_NOTE}>
        {webT(hub === "target" ? "settings.account.recovery.guideHubThere" : "settings.account.recovery.guideHubThird", { machine: guide.hubName ?? "" })}
      </p>
    );
  }
  if (target === null) {
    return <p style={DIALOG_NOTE}>{webT("settings.account.recovery.wizHub", { option: webT("authGate.recovery.makeHub") })}</p>;
  }
  if (hub === "none") return <p data-guide-hub="none" style={DIALOG_NOTE}>{webT("settings.account.recovery.guideHubNone")}</p>;
  if (hub === "unseen") return <p role="status" data-guide-hub="unseen" style={DIALOG_NOTE}>{webT("settings.account.recovery.guideHubUnseen")}</p>;
  const move = resolveLiveFleetHubCallbacks()?.onSetHome;
  const check = evaluateWebHubCandidate({ machine: target, snapshot: view.fleet, live: view.fleet !== null, hostControlsAvailable: move !== undefined });
  const reason = hubDisabledReasonText(check.disabledReason, webT);
  const run = async () => {
    if (move === undefined) return;
    // Moving the Hub to it says that this is the one, also when it was connected before the guide opened.
    onChoose(target.status.machine.nodeId);
    setBusy(true);
    setError(null);
    setAsked(false);
    await move(target, { confirmSwitch: true }).then(
      () => setAsked(true),
      (failure: unknown) => setError(failure instanceof Error ? failure.message : String(failure)),
    );
    setBusy(false);
  };
  return (
    <>
      <p style={DIALOG_NOTE}>{webT("settings.account.recovery.guideHubHere", { machine: nameOf(target) })}</p>
      {check.canSetAsHub && check.mode === "switch" ? (
        <button type="button" className="goat2-modal-btn" data-variant="primary" data-guide-move-hub={target.status.machine.nodeId} disabled={busy} onClick={() => void run()} style={{ alignSelf: "flex-start" }}>
          {webT("settings.account.recovery.guideMove", { machine: nameOf(target) })}
        </button>
      ) : (
        <p data-guide-move-blocked="" style={DIALOG_NOTE}>
          {reason !== null ? reason + " " : null}
          {webT("settings.account.recovery.guideMoveThere", { machine: nameOf(target), action: webT("settings.account.recovery.moveHubAction") })}
        </p>
      )}
      {asked ? <p role="status" data-guide-asked="" style={DIALOG_NOTE}>{webT("settings.account.recovery.guideAsked")}</p> : null}
      {error !== null ? <p role="alert" data-guide-move-error="" style={DIALOG_ALERT}><HostErrorText message={error} /></p> : null}
    </>
  );
}

/** How the new computer connects: a sign-in there with an approval here, or a code from here. */
function ConnectHelp({ wizard }: { readonly wizard: ReplaceWizard }) {
  const webT = useWebT();
  const locale = useWebLocale();
  const [copy, setCopy] = useState<{ readonly token: string; readonly ok: boolean } | null>(null);
  const { invite } = wizard;
  const expiresAtMs = invite ? Date.parse(invite.expiresAt) : Number.NaN;
  const expired = useDeadlinePassed(Number.isNaN(expiresAtMs) ? null : expiresAtMs);
  const usable = invite !== null && !expired ? invite : null;
  const copied = usable !== null && copy?.token === usable.token ? copy.ok : null;
  const copyToken = (token: string) => {
    void writeClipboardText(token).then(
      () => setCopy({ token, ok: true }),
      () => setCopy({ token, ok: false }),
    );
  };
  return (
    <>
      <p style={DIALOG_NOTE}>{webT("settings.account.recovery.wizSignIn")}</p>
      {wizard.canInvite ? <p style={DIALOG_NOTE}>{webT("settings.account.recovery.wizApprove")}</p> : <p data-replace-wizard-no-invite="" style={DIALOG_NOTE}>{webT("settings.account.recovery.wizNoInvite")}</p>}
      {wizard.busy ? <p role="status" style={DIALOG_NOTE}>{webT("fleet.add.pen.generatingInvite")}</p> : null}
      {wizard.error !== null ? (
        <p role="alert" data-replace-wizard-error="" style={DIALOG_ALERT}><HostErrorText message={wizard.error} /></p>
      ) : null}
      {usable !== null ? (
        <div style={{ display: "flex", gap: 16, alignItems: "flex-start", flexWrap: "wrap" }}>
          <div data-replace-wizard-qr="" style={{ padding: 8, borderRadius: "max(1px, calc(var(--radius-control) - 2px))", backgroundColor: "white", lineHeight: 0, border: "1px solid var(--goat2-border)" }}>
            <QRCodeSvg value={usable.token} size={132} level="M" marginSize={1} title={webT("settings.account.recovery.wizQr")} />
          </div>
          <div style={{ ...STACK, flex: "1 1 200px", minWidth: 0 }}>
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
    </>
  );
}
