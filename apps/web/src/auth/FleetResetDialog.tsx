// Resetting the account's fleet from this computer, step by step: what changes, the confirmation in the browser, the
// typed phrase, then the wait. Nothing is confirmed on the person's behalf (fleetResetStore.ts owns the steps).
import { useId, type FormEvent } from "react";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { useImeSafeFormProps } from "../ui-state/imeForm.ts";
import { hasDesktopOpener, openInDesktopBrowser } from "./browserTab.ts";
import { FLEET_RESET_HELP_URL } from "./cloudAccountCodec.ts";
import { FLEET_RESET_CONFIRM_PHRASE } from "./cloudAccountRecoveryApi.ts";
import {
  cancelFleetReset,
  finishFleetResetFromTap,
  type FleetResetError,
  fleetResetPhraseMatches,
  reopenFleetResetPageFromTap,
  setFleetResetPhrase,
  setFleetResetRecoveryCode,
  startFleetResetFromTap,
  submitFleetReset,
  useFleetResetDialog,
} from "./fleetResetStore.ts";
import { DIALOG_ALERT, DIALOG_NOTE, DIALOG_TEXT, RecoveryDialog } from "./RecoveryDialog.tsx";

const ERROR_KEY: Readonly<Record<FleetResetError, WebTranslationKey>> = {
  start: "authGate.recovery.errStart",
  unsupported: "authGate.recovery.errUnsupported",
  blocked: "authGate.recovery.errBlocked",
  blockedUnsure: "authGate.recovery.errBlockedUnsure",
  usedUp: "authGate.recovery.errUsedUp",
  bind: "authGate.recovery.errBind",
  applied: "authGate.recovery.errApplied",
  lost: "authGate.recovery.errLost",
  recoveryNeeded: "authGate.recovery.errRecoveryNeeded",
  recoveryWrong: "authGate.recovery.errRecoveryWrong",
  rate: "authGate.recovery.errRate",
  expired: "authGate.recovery.errExpired",
  generic: "authGate.recovery.errGeneric",
};
/** After these the browser confirmation is spent, so the way on is a new one. */
const NEEDS_NEW_CONFIRMATION: ReadonlySet<FleetResetError> = new Set(["usedUp", "expired", "lost", "bind", "start", "generic"]);
/** Each step takes the focus with it: the button that led here is gone. */
const focusOnMount = (node: HTMLElement | null) => node?.focus();

/** rank: which of several mounted screens draws it, the highest one (the sign-in gate covers Settings). */
export function FleetResetDialog({ rank }: { readonly rank: number }) {
  const tr = useWebT();
  const reset = useFleetResetDialog(rank);
  const phraseId = useId();
  const recoveryId = useId();
  const imeForm = useImeSafeFormProps();
  if (reset.phase === "closed") return null;

  const waiting = reset.phase === "waiting";
  const confirming = reset.phase === "confirm";
  const restart = reset.busy === "start" || (reset.error !== null && NEEDS_NEW_CONFIRMATION.has(reset.error));
  const asking = confirming && !restart && reset.error !== "unsupported" && reset.error !== "applied";
  const close = () => void cancelFleetReset();
  const start = () => void startFleetResetFromTap();
  const submit = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    void submitFleetReset();
  };

  return (
    <RecoveryDialog
      name="fleet-reset"
      title={tr("authGate.meshJoinFleetResetCta")}
      busy={reset.busy === "cancel"}
      onClose={close}
      footer={
        <>
          <button type="button" className="goat2-modal-btn" data-fleet-reset-cancel="" disabled={reset.busy === "cancel"} onClick={close}>
            {tr("onboarding.action.cancel")}
          </button>
          {reset.phase === "explain" && reset.error !== "unsupported" ? (
            <button type="button" className="goat2-modal-btn" data-variant="primary" data-fleet-reset-start="" disabled={reset.busy !== null} onClick={start}>
              {tr("authGate.recovery.resetStart")}
            </button>
          ) : null}
          {confirming && restart ? (
            <button type="button" className="goat2-modal-btn" data-variant="primary" data-fleet-reset-restart="" ref={focusOnMount} disabled={reset.busy !== null} onClick={start}>
              {tr(reset.error === "bind" ? "authGate.recovery.resetFinish" : "authGate.recovery.resetRestart")}
            </button>
          ) : null}
          {reset.error === "applied" ? (
            <button type="button" className="goat2-modal-btn" data-variant="primary" data-fleet-reset-sign-in="" ref={focusOnMount} onClick={finishFleetResetFromTap}>
              {tr("authGate.meshJoinSignInAgain")}
            </button>
          ) : null}
          {asking ? (
            <button
              type="submit"
              form={phraseId + "-form"}
              className="goat2-modal-btn"
              data-variant="danger"
              data-fleet-reset-submit=""
              disabled={
                reset.busy !== null ||
                !fleetResetPhraseMatches(reset.phrase) ||
                (reset.askRecoveryCode && reset.recoveryCode.trim() === "")
              }
            >
              {tr("authGate.recovery.resetSubmit")}
            </button>
          ) : null}
        </>
      }
    >
      {reset.phase === "explain" ? (
        <ul style={{ ...DIALOG_TEXT, paddingLeft: 18, display: "flex", flexDirection: "column", gap: 6 }}>
          <li>{tr("authGate.recovery.resetOld")}</li>
          <li>{tr("authGate.recovery.resetFiles")}</li>
          <li>{tr("authGate.recovery.resetPlan")}</li>
          <li>{tr("authGate.recovery.resetBrowser")}</li>
        </ul>
      ) : null}

      {asking || waiting ? (
        <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
          <span style={DIALOG_NOTE}>{tr("authGate.recovery.resetCode")}</span>
          <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 12, flexWrap: "wrap" }}>
            <output data-fleet-reset-code="" style={{ ...DIALOG_TEXT, fontFamily: "var(--font-mono)", fontSize: 20, lineHeight: "28px", fontWeight: 600, letterSpacing: "0.06em" }}>
              {reset.userCode}
            </output>
            <button type="button" className="goat2-modal-btn" data-fleet-reset-open-page="" onClick={() => void reopenFleetResetPageFromTap()}>
              {tr("authGate.openSignInPage")}
            </button>
          </div>
          {reset.pageBlocked ? (
            <p role="alert" style={DIALOG_ALERT}>{tr(hasDesktopOpener() ? "authGate.browserOpenFailed" : "authGate.popupBlocked")}</p>
          ) : null}
        </div>
      ) : null}

      {asking ? (
        <form {...imeForm} id={phraseId + "-form"} onSubmit={submit} style={{ display: "flex", flexDirection: "column", gap: 12 }}>
          <label htmlFor={phraseId} style={{ ...DIALOG_NOTE, display: "flex", flexDirection: "column", gap: 6 }}>
            {tr("authGate.recovery.resetPhrase", { phrase: FLEET_RESET_CONFIRM_PHRASE })}
            <input
              ref={reset.askRecoveryCode ? undefined : focusOnMount}
              id={phraseId}
              className="goat2-modal-input"
              data-fleet-reset-phrase=""
              value={reset.phrase}
              autoComplete="off"
              spellCheck={false}
              onChange={(event) => setFleetResetPhrase(event.target.value)}
            />
          </label>
          {reset.askRecoveryCode ? (
            <label htmlFor={recoveryId} style={{ ...DIALOG_NOTE, display: "flex", flexDirection: "column", gap: 6 }}>
              {tr("authGate.recovery.resetRecovery")}
              <input
                ref={focusOnMount}
                id={recoveryId}
                className="goat2-modal-input"
                data-fleet-reset-recovery=""
                value={reset.recoveryCode}
                autoComplete="off"
                spellCheck={false}
                onChange={(event) => setFleetResetRecoveryCode(event.target.value)}
              />
            </label>
          ) : null}
        </form>
      ) : null}

      {waiting ? (
        <>
          <p role="status" ref={focusOnMount} tabIndex={-1} data-fleet-reset-waiting="" style={{ ...DIALOG_TEXT, outline: "none" }}>{tr("authGate.recovery.resetWaiting")}</p>
          <p style={DIALOG_NOTE}>{tr("authGate.recovery.resetCancelNote")}</p>
        </>
      ) : null}

      {reset.error !== null ? (
        <p role="alert" data-fleet-reset-error={reset.error} style={DIALOG_ALERT}>{tr(ERROR_KEY[reset.error])}</p>
      ) : null}
      {reset.error === "unsupported" ? (
        <a
          href={FLEET_RESET_HELP_URL}
          target="_blank"
          rel="noopener noreferrer"
          className="goat2-modal-btn"
          style={{ alignSelf: "flex-start", textDecoration: "none" }}
          onClick={(event) => {
            if (!hasDesktopOpener()) return;
            event.preventDefault();
            void openInDesktopBrowser(FLEET_RESET_HELP_URL);
          }}
        >
          {tr("authGate.meshJoinContactSupport")}
        </a>
      ) : null}
    </RecoveryDialog>
  );
}
