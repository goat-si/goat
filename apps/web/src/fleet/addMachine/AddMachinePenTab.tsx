// Pen 2 desktop-to-desktop pairing tab: invite another computer (single-use invite code + OS commands +
// honest listening status) and join another computer (invite token or anonymous solo 6-digit SAS code join).
import { useRef, useState } from "react";
import type { LanConnectionsStatus, MachineInvite, MachineRef } from "@goat2/contracts-rs";
import { writeClipboardText } from "../../bot-home/useCopyFeedback.ts";
import { useDeadlinePassed } from "../../hooks/useDeadline.ts";
import { HostErrorText } from "../../i18n/HostErrorText.tsx";
import { useWebT } from "../../i18n/index.ts";
import { deadlineAfter } from "../../lib/clock.ts";
import { derivePenMachineSlug, isValidPenMachineName } from "../../onboarding/machineSlug.ts";
import { formatSasCode } from "../../onboarding/onboardingStyles.ts";
import { Button, INK, MUTED, FAINT, text } from "../../providers/ui.tsx";
import { CopyIcon, SignalIcon } from "./icons.tsx";
import { isImeComposingEvent } from "../../ui-state/ime.ts";
import {
  classifyJoinInput,
  type AddMachineIdentityInfo,
  type AddMachinePort,
  type CodeJoinPhase,
} from "./types.ts";

export interface AddMachinePenTabProps {
  readonly port: AddMachinePort;
  readonly identity?: AddMachineIdentityInfo | undefined;
  readonly canCodeJoin: boolean;
  readonly lanStatus: LanConnectionsStatus | null;
  readonly leased: boolean;
  readonly invite: MachineInvite | null;
  readonly inviteBusy: boolean;
  readonly inviteError: string | null;
  readonly onGenerateInvite: () => void;
  readonly joinInput: string;
  readonly onJoinInputChange: (value: string) => void;
  readonly joinName: string;
  readonly onJoinNameChange: (value: string) => void;
  readonly joinBusy: boolean;
  readonly joinError: string | null;
  readonly joinSuccessMachines: number | null;
  readonly onSubmitJoin: () => void;
  readonly codeJoin: CodeJoinPhase;
  readonly onConfirmCodeJoin: () => void;
  readonly onCancelCodeJoin: () => void;
  readonly onResetCodeJoin: () => void;
  readonly onSwitchToSsh: (target?: string) => void;
  readonly onClose: () => void;
  readonly joinedPeerName?: string | null;
  readonly dispatchTarget?: { readonly nodeId: string; readonly name: string; readonly online: boolean } | null;
  readonly onDispatchMachine?: ((machine: MachineRef) => void) | undefined;
}

/** False where the page has no clipboard (plain HTTP on a local network) or the browser refuses the write. */
async function copyText(value: string): Promise<boolean> {
  try {
    await writeClipboardText(value);
    return true;
  } catch {
    return false;
  }
}

const COPIED_MS = 2000;
type InviteCopyField = "token" | "command";
interface InviteCopyResult {
  readonly field: InviteCopyField;
  readonly value: string;
  readonly ok: boolean;
  readonly until: number;
}

/**
 * Copy feedback for the invite code and its command, in both tabs. "Copied" lasts two seconds. A failure stays until
 * the next try, because the person then has to copy by hand. A result belongs to the value it was for, so a new invite
 * or another system's command starts clean.
 */
export function useInviteCopy() {
  const [result, setResult] = useState<InviteCopyResult | null>(null);
  const copiedPassed = useDeadlinePassed(result?.ok ? result.until : null);
  const latest = useRef(0);
  const reset = () => {
    latest.current += 1;
    setResult(null);
  };
  const copy = (field: InviteCopyField, value: string) => {
    reset();
    const request = latest.current;
    void copyText(value).then((ok) => {
      if (latest.current === request) setResult({ field, value, ok, until: deadlineAfter(COPIED_MS) });
    });
  };
  const stateOf = (field: InviteCopyField, value: string): "idle" | "copied" | "failed" => {
    if (result === null || result.field !== field || result.value !== value) return "idle";
    if (!result.ok) return "failed";
    return copiedPassed ? "idle" : "copied";
  };
  return { copy, reset, stateOf };
}

export function InviteCopyFailed({ field }: { readonly field: InviteCopyField }) {
  const webT = useWebT();
  return (
    <div role="alert" className="add-machine-alert" data-add-machine-copy-failed={field}>
      {webT("fleet.recovery.failed")}
    </div>
  );
}

export function AddMachinePenTab(props: AddMachinePenTabProps) {
  const webT = useWebT();
  const inviteCopy = useInviteCopy();
  const [commandOs, setCommandOs] = useState<"unix" | "windows">("unix");
  const identityLoaded = props.identity !== undefined;
  const isMultiMember = identityLoaded && props.identity.machines > 1;
  const isAccountBound = props.identity?.account === "account";
  const showJoinSection = identityLoaded && (Boolean(props.port.joinInvite) || props.canCodeJoin);
  const detected = classifyJoinInput(props.joinInput);
  const joinNameTrimmed = props.joinName.trim();
  const joinNameInvalid = joinNameTrimmed !== "" && !isValidPenMachineName(joinNameTrimmed);
  const joinNameSlug = joinNameInvalid ? derivePenMachineSlug(joinNameTrimmed) : null;

  // Dedicated 6-digit SAS verification view while an anonymous code join is active.
  if (props.codeJoin.kind === "verify" || props.codeJoin.kind === "waiting") {
    const waiting = props.codeJoin.kind === "waiting";
    return (
      <div className="add-machine-section" data-add-machine-sas-panel="">
        <div style={text(14, INK, 600)}>{webT("fleet.add.pen.sasTitle", { peer: props.codeJoin.peerName })}</div>
        <div style={text(13, MUTED)}>{webT("fleet.add.pen.sasSubtitle", { peer: props.codeJoin.peerName })}</div>
        <code className="add-machine-code-plate add-machine-sas-plate" data-add-machine-sas-code="">
          {formatSasCode(props.codeJoin.code)}
        </code>
        {waiting ? (
          <div role="status" aria-live="polite" style={text(13, MUTED)}>
            {webT("fleet.add.pen.sasWaiting", { peer: props.codeJoin.peerName })}
          </div>
        ) : null}
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button onClick={props.onCancelCodeJoin}>
            {waiting ? webT("fleet.add.cancel") : webT("fleet.add.pen.sasMismatch")}
          </Button>
          {!waiting ? (
            <Button primary onClick={props.onConfirmCodeJoin}>
              {webT("fleet.add.pen.sasConfirm")}
            </Button>
          ) : null}
        </div>
      </div>
    );
  }

  // Joined confirmation view (either invite join or SAS code join).
  if (props.joinSuccessMachines !== null || props.codeJoin.kind === "joined") {
    const total = props.joinSuccessMachines ?? (props.codeJoin.kind === "joined" ? props.codeJoin.machines ?? null : null);
    const dispatchTarget = props.dispatchTarget ?? null;
    return (
      <div className="add-machine-section" data-add-machine-pen-joined="">
        <div role="status" aria-live="polite" style={text(14, INK, 600)}>
          {props.joinedPeerName
            ? webT("fleet.add.joined", { name: props.joinedPeerName })
            : webT("fleet.add.pen.joinedTitle")}
        </div>
        <div style={text(13, MUTED)}>
          {total !== null ? webT("fleet.add.pen.joinedCount", { count: String(total) }) : webT("fleet.add.pen.joinedSubtitle")}
        </div>
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          {dispatchTarget && props.onDispatchMachine ? (
            <>
              <Button onClick={props.onClose}>{webT("fleet.add.done")}</Button>
              <Button
                primary
                actionId={`dispatch:${dispatchTarget.nodeId}`}
                onClick={() => props.onDispatchMachine?.({ nodeId: dispatchTarget.nodeId, name: dispatchTarget.name })}
              >
                {webT("fleet.add.startThreadOn", { name: dispatchTarget.name })}
              </Button>
            </>
          ) : (
            <Button primary onClick={props.onClose}>
              {webT("fleet.add.done")}
            </Button>
          )}
        </div>
      </div>
    );
  }

  const commandText =
    commandOs === "windows"
      ? (props.invite?.windowsCommand ?? props.invite?.command ?? null)
      : (props.invite?.command ?? props.invite?.windowsCommand ?? null);

  return (
    <>
      {isAccountBound ? (
        <div role="note" data-add-machine-account-shortcut="" className="add-machine-notice">
          <span>{webT("fleet.add.pen.sameAccountHint")}</span>
        </div>
      ) : null}

      {props.leased ? (
        <div role="note" data-add-machine-lan-lease="" className="add-machine-notice">
          <SignalIcon className="add-machine-notice-icon" />
          <span>
            {props.lanStatus?.relayOnly ? webT("fleet.add.lanLeaseRelayOnly") : webT("fleet.add.lanLease")}
          </span>
        </div>
      ) : null}

      {/* Section 1: Invite another computer to join this fleet */}
      {props.port.createInvite ? (
        <section className="add-machine-section" data-add-machine-invite-section="">
          <div className="add-machine-section-header">
            <span className="add-machine-section-title">{webT("fleet.add.pen.inviteTitle")}</span>
            {props.invite ? (
              <Button disabled={props.inviteBusy} onClick={props.onGenerateInvite}>
                {webT("fleet.add.pen.regenerateInvite")}
              </Button>
            ) : null}
          </div>
          <div style={text(13, MUTED)}>{webT("fleet.add.pen.inviteDescription")}</div>

          {props.invite ? (
            <div className="add-machine-inline-card" data-add-machine-invite-card="">
              <div className="add-machine-section-header">
                <span style={text(12, MUTED, 500)}>{webT("fleet.add.pen.inviteCodeLabel")}</span>
                <Button
                  onClick={() => {
                    const token = props.invite?.token;
                    if (token) inviteCopy.copy("token", token);
                  }}
                >
                  <span style={{ display: "inline-flex", alignItems: "center", gap: 5 }}>
                    <CopyIcon />
                    {inviteCopy.stateOf("token", props.invite.token) === "copied" ? webT("fleet.add.copied") : webT("fleet.add.copy")}
                  </span>
                </Button>
              </div>
              <code className="add-machine-code-plate" data-add-machine-invite-token="">
                {props.invite.token}
              </code>
              {inviteCopy.stateOf("token", props.invite.token) === "failed" ? <InviteCopyFailed field="token" /> : null}
              <div style={text(12, FAINT)}>{webT("fleet.add.pen.inviteExpiryHint")}</div>

              {commandText ? (
                <details data-add-machine-invite-commands="">
                  <summary style={{ ...text(12, MUTED, 500), cursor: "pointer" }}>
                    {webT("fleet.add.pen.terminalCommandToggle")}
                  </summary>
                  <div style={{ display: "flex", flexDirection: "column", gap: 8, marginTop: 8 }}>
                    <div className="add-machine-section-header">
                      <div className="add-machine-os-switch" role="group" aria-label={webT("fleet.add.pen.osLabel")}>
                        <button
                          type="button"
                          className="add-machine-os-btn"
                          aria-pressed={commandOs === "unix"}
                          onClick={() => {
                            setCommandOs("unix");
                            inviteCopy.reset();
                          }}
                        >
                          {webT("fleet.add.pen.osUnix")}
                        </button>
                        <button
                          type="button"
                          className="add-machine-os-btn"
                          aria-pressed={commandOs === "windows"}
                          onClick={() => {
                            setCommandOs("windows");
                            inviteCopy.reset();
                          }}
                        >
                          {webT("fleet.add.pen.osWindows")}
                        </button>
                      </div>
                      <Button onClick={() => inviteCopy.copy("command", commandText)}>
                        <span style={{ display: "inline-flex", alignItems: "center", gap: 5 }}>
                          <CopyIcon />
                          {inviteCopy.stateOf("command", commandText) === "copied" ? webT("fleet.add.copied") : webT("fleet.add.copyCommand")}
                        </span>
                      </Button>
                    </div>
                    <code className="add-machine-code-plate" data-add-machine-invite-command="">
                      {commandText}
                    </code>
                    {inviteCopy.stateOf("command", commandText) === "failed" ? <InviteCopyFailed field="command" /> : null}
                  </div>
                </details>
              ) : null}
            </div>
          ) : (
            <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
              <Button primary disabled={props.inviteBusy} onClick={props.onGenerateInvite}>
                {props.inviteBusy ? webT("fleet.add.pen.generatingInvite") : webT("fleet.add.pen.generateInvite")}
              </Button>
            </div>
          )}

          {props.inviteError ? (
            <div role="alert" className="add-machine-alert" data-add-machine-invite-error="">
              <HostErrorText message={props.inviteError} />
            </div>
          ) : null}
        </section>
      ) : null}

      {(props.port.createInvite && showJoinSection) ? <hr className="add-machine-divider" /> : null}

      {/* Section 2: Join another computer */}
      {showJoinSection ? (
        <section className="add-machine-section" data-add-machine-join-section="">
          <span className="add-machine-section-title">{webT("fleet.add.pen.joinTitle")}</span>
          {isMultiMember ? (
            <div style={text(13, MUTED)}>
              {webT("fleet.add.pen.alreadyInFleetHint", { count: String(props.identity?.machines ?? 2) })}
            </div>
          ) : (
            <>
              <div style={text(13, MUTED)}>
                {props.canCodeJoin
                  ? webT("fleet.add.pen.joinDescriptionBoth")
                  : isAccountBound
                    ? webT("fleet.add.pen.joinDescriptionAccount")
                    : webT("fleet.add.pen.joinDescriptionInvite")}
              </div>
              <div style={{ display: "flex", gap: 8, alignItems: "center" }}>
                <input
                  name="pen-join-input"
                  data-add-machine-join-input=""
                  className="add-machine-input add-machine-input-mono"
                  value={props.joinInput}
                  disabled={props.joinBusy || props.codeJoin.kind === "starting"}
                  autoComplete="off"
                  spellCheck={false}
                  placeholder={
                    props.canCodeJoin
                      ? webT("fleet.add.pen.joinPlaceholderBoth")
                      : webT("fleet.add.pen.joinPlaceholderInvite")
                  }
                  onChange={(e) => props.onJoinInputChange(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" && !isImeComposingEvent(e) && !props.joinBusy && props.codeJoin.kind !== "starting") {
                      props.onSubmitJoin();
                    }
                  }}
                />
                <Button
                  primary={!props.invite}
                  disabled={props.joinBusy || props.codeJoin.kind === "starting" || detected.kind === "empty" || joinNameInvalid}
                  onClick={props.onSubmitJoin}
                >
                  {props.joinBusy || props.codeJoin.kind === "starting"
                    ? webT("fleet.add.connectingShort")
                    : webT("fleet.add.pen.joinAction")}
                </Button>
              </div>
              <label style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                <span style={text(12, MUTED, 500)}>{webT("fleet.add.pen.joinNameLabel")}</span>
                <input
                  name="pen-join-name"
                  data-add-machine-join-name=""
                  className="add-machine-input add-machine-input-mono"
                  value={props.joinName}
                  disabled={props.joinBusy || props.codeJoin.kind === "starting"}
                  autoComplete="off"
                  autoCapitalize="none"
                  spellCheck={false}
                  maxLength={64}
                  aria-invalid={joinNameInvalid || undefined}
                  placeholder={props.identity?.machineName || webT("fleet.add.pen.joinNamePlaceholder")}
                  onChange={(e) => props.onJoinNameChange(e.target.value)}
                />
              </label>
              {joinNameInvalid ? (
                <div className="add-machine-inline-card" data-add-machine-join-name-invalid="">
                  <div style={text(12, MUTED)}>{webT("onboarding.j0.machineInvalid")}</div>
                  {joinNameSlug !== null ? (
                    <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8, flexWrap: "wrap" }}>
                      <span style={text(12, MUTED)}>{webT("onboarding.j0.machineAsciiSuggestion", { slug: joinNameSlug })}</span>
                      <Button onClick={() => props.onJoinNameChange(joinNameSlug)}>
                        {webT("onboarding.j0.machineUseSlug", { slug: joinNameSlug })}
                      </Button>
                    </div>
                  ) : null}
                </div>
              ) : null}
              {props.joinError ? (
                <div role="alert" className="add-machine-alert" data-add-machine-join-error="">
                  <HostErrorText message={props.joinError} />
                </div>
              ) : null}
              {props.codeJoin.kind === "error" ? (() => {
                const err = props.codeJoin;
                return (
                  <div role="alert" className="add-machine-inline-card" data-add-machine-code-join-error="">
                    <div className="add-machine-alert">
                      <HostErrorText message={err.message} />
                    </div>
                    <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
                      {err.peerAddress ? (
                        <Button onClick={() => props.onSwitchToSsh(err.peerAddress)}>
                          {webT("fleet.add.pen.useSshFallback")}
                        </Button>
                      ) : null}
                      <Button onClick={props.onResetCodeJoin}>{webT("fleet.add.tryAgain")}</Button>
                    </div>
                  </div>
                );
              })() : null}
            </>
          )}
        </section>
      ) : null}
    </>
  );
}
