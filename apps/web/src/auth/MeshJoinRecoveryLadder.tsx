// Ways to connect when no other computer approves: an invite code from one of them, with the choice to move the Hub here,
// and for a person who has none of them left, the fleet reset or, where the service has none, a request to support.
import { useId, useState, type FormEvent } from "react";
import { classifyJoinInput } from "../fleet/addMachine/types.ts";
import { HostErrorText } from "../i18n/HostErrorText.tsx";
import { useWebT } from "../i18n/index.ts";
import { CheckIcon, CopyIcon, ExternalLinkIcon } from "../solarEntry.ts";
import { useImeSafeFormProps } from "../ui-state/imeForm.ts";
import { ALERT_BOX, CODE_INPUT_STYLE, COMPACT_BTN, DANGER, DANGER_BORDER, FONT, INK, MONO, MUTED, SECONDARY_BTN } from "./authGateStyles.ts";
import { hasDesktopOpener, openInDesktopBrowser } from "./browserTab.ts";
import { refreshCloudAccountStatus } from "./cloudAccountClient.ts";
import { FLEET_RESET_HELP_URL, type CloudAccountMeshJoinInfo, type CloudAuthProvider } from "./cloudAccountCodec.ts";
import { armDeviceReplacement, cancelDeviceReplacement, isReplaceRunning, useDeviceReplacement } from "./deviceReplacementStore.ts";
import { openFleetReset } from "./fleetResetStore.ts";
import { useRecoveryHost } from "./useRecoveryHost.ts";

const HEADING = { margin: 0, fontFamily: FONT, fontSize: 13, lineHeight: "20px", fontWeight: 600, color: INK } as const;
const HINT = { margin: 0, fontFamily: FONT, fontSize: 12.5, lineHeight: "18px", color: MUTED } as const;
const GROUP = { display: "flex", flexDirection: "column", gap: 8 } as const;

function InviteRung() {
  const tr = useWebT();
  const { client, canInvite, botCount } = useRecoveryHost();
  const replacement = useDeviceReplacement();
  const imeForm = useImeSafeFormProps();
  const inputId = useId();
  const [value, setValue] = useState("");
  const [phase, setPhase] = useState<"idle" | "joining" | "joined">("idle");
  const [error, setError] = useState<string | null>(null);
  if (client === null || !canInvite) return null;

  const submit = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (phase === "joining" || replacement.busy !== null) return;
    const parsed = classifyJoinInput(value);
    if (parsed.kind !== "token") {
      setError(tr("authGate.recovery.inviteInvalid"));
      return;
    }
    setPhase("joining");
    setError(null);
    const answer = await client.machineJoinInvite({ token: parsed.token });
    if (!answer.ok) {
      setPhase("idle");
      setError(answer.message);
      return;
    }
    setValue("");
    setPhase("joined");
    // The account may still ask for a sign-in; its status says so and the screen follows it.
    await refreshCloudAccountStatus({ silent: true, immediate: true });
  };

  return (
    <form {...imeForm} data-mesh-join-invite="" onSubmit={(event) => void submit(event)} style={{ ...GROUP, gap: 10 }}>
      <div style={{ ...GROUP, gap: 2 }}>
        <h3 style={HEADING}>{tr("authGate.recovery.inviteTitle")}</h3>
        <p style={HINT}>{tr("authGate.recovery.inviteHint", { action: tr("settings.account.recovery.replaceAction") })}</p>
      </div>
      <div style={{ display: "flex", gap: 8 }}>
        <input
          id={inputId}
          type="text"
          data-mesh-join-invite-input=""
          aria-label={tr("authGate.recovery.inviteLabel")}
          placeholder={tr("authGate.recovery.inviteLabel")}
          autoComplete="off"
          spellCheck={false}
          disabled={phase === "joining"}
          value={value}
          onChange={(event) => {
            setValue(event.target.value);
            setError(null);
          }}
          style={{ ...CODE_INPUT_STYLE, textTransform: "none", letterSpacing: 0, fontSize: 13, flex: 1, minWidth: 0 }}
        />
        <button
          type="submit"
          className="goat2-onb-btn-secondary"
          data-mesh-join-invite-submit=""
          disabled={phase === "joining" || replacement.busy !== null || value.trim() === ""}
          style={{ ...SECONDARY_BTN, width: "auto", flexShrink: 0 }}
        >
          {tr(phase === "joining" ? "authGate.recovery.inviteBusy" : "authGate.handoffConnectCta")}
        </button>
      </div>
      {error !== null ? (
        <div role="alert" data-mesh-join-invite-error="" style={ALERT_BOX}><HostErrorText message={error} /></div>
      ) : null}
      {phase === "joined" ? <p role="status" data-mesh-join-invite-joined="" style={HINT}>{tr("authGate.recovery.inviteJoined")}</p> : null}
      {botCount > 0 ? (
        <p data-mesh-join-bots-warning="" style={HINT}>{tr("authGate.recovery.botsWarning", { count: botCount })}</p>
      ) : null}
    </form>
  );
}

/** Moving the Hub here once this computer is connected, whichever way it connects. */
export function HubChoice() {
  const tr = useWebT();
  const replacement = useDeviceReplacement();
  if (replacement.supported !== true) return null;
  // The box shows what the host holds, so a request that ran out unticks it; while one is sent, what was asked for.
  const makeHub = replacement.busy === null ? isReplaceRunning(replacement.status) : replacement.busy === "arm";
  const ranOut = replacement.status?.phase === "failed" ? replacement.status.error : null;
  return (
    <div style={GROUP}>
      <label style={{ display: "flex", alignItems: "flex-start", gap: 8, cursor: "pointer" }}>
        <input
          type="checkbox"
          data-mesh-join-make-hub=""
          checked={makeHub}
          disabled={replacement.busy !== null}
          onChange={(event) => void (event.target.checked ? armDeviceReplacement({ preferMakeHub: true }) : cancelDeviceReplacement())}
          style={{ margin: "2px 0 0", accentColor: INK }}
        />
        <span style={{ ...GROUP, gap: 2 }}>
          <span style={{ ...HINT, color: INK, fontWeight: 500 }}>{tr("authGate.recovery.makeHub")}</span>
          <span style={HINT}>{tr("authGate.recovery.makeHubHint")}</span>
        </span>
      </label>
      {ranOut !== null ? <p role="status" style={HINT}><HostErrorText message={ranOut} /></p> : null}
    </div>
  );
}

export interface FleetResetRungProps {
  readonly meshJoin: CloudAccountMeshJoinInfo;
  readonly provider: CloudAuthProvider;
  readonly title?: string;
}

export function FleetResetRung({ meshJoin, provider, title }: FleetResetRungProps) {
  const tr = useWebT();
  const [copied, setCopied] = useState(false);
  const fleetId = meshJoin.targetMeshId;
  const copy = async (value: string) => {
    try {
      await navigator.clipboard.writeText(value);
      setCopied(true);
    } catch {
      setCopied(false);
    }
  };
  if (meshJoin.fleetResetSupported === true) {
    return (
      <div data-mesh-join-reset-rung="self" style={GROUP}>
        <h3 style={HEADING}>{title ?? tr("authGate.recovery.resetHeading")}</h3>
        <p style={HINT}>{tr("authGate.recovery.resetHint")}</p>
        <button
          type="button"
          className="goat2-onb-btn-secondary"
          data-mesh-join-fleet-reset=""
          onClick={() => openFleetReset(provider)}
          style={{ ...SECONDARY_BTN, color: DANGER, border: "1px solid " + DANGER_BORDER }}
        >
          {tr("authGate.meshJoinFleetResetCta")}
        </button>
      </div>
    );
  }
  return (
    <div data-mesh-join-reset-rung="support" style={GROUP}>
      <h3 style={HEADING}>{title ?? tr("authGate.recovery.resetHeading")}</h3>
      {fleetId !== null ? <p style={HINT}>{tr("authGate.recovery.supportHint")}</p> : null}
      {fleetId !== null ? (
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
          <span style={{ ...HINT, minWidth: 0 }}>
            {tr("authGate.recovery.fleetId")}{" "}
            <output data-mesh-join-fleet-id="" style={{ fontFamily: MONO, color: INK, overflowWrap: "anywhere" }}>{fleetId}</output>
          </span>
          <button type="button" className="goat2-onb-btn-secondary" data-mesh-join-fleet-id-copy="" onClick={() => void copy(fleetId)} style={{ ...COMPACT_BTN, minHeight: 32, padding: "4px 10px", flexShrink: 0 }}>
            {copied ? <CheckIcon size={12} /> : <CopyIcon size={12} />}
            <span>{tr(copied ? "settings.account.copiedAction" : "settings.account.copyIdShort")}</span>
          </button>
        </div>
      ) : null}
      <a
        href={FLEET_RESET_HELP_URL}
        target="_blank"
        rel="noopener noreferrer"
        className="goat2-onb-btn-secondary"
        data-mesh-join-support-reset=""
        onClick={(event) => {
          if (!hasDesktopOpener()) return;
          event.preventDefault();
          void openInDesktopBrowser(FLEET_RESET_HELP_URL);
        }}
        style={{ ...SECONDARY_BTN, textDecoration: "none" }}
      >
        <ExternalLinkIcon size={14} />
        <span>{tr("authGate.recovery.supportCta")}</span>
      </a>
    </div>
  );
}

/** hubChoice false: the screen around it already shows that choice. */
export function MeshJoinRecoveryLadder({ meshJoin, provider, hubChoice = true }: Omit<FleetResetRungProps, "title"> & { readonly hubChoice?: boolean }) {
  return (
    <div data-mesh-join-ladder="" style={{ display: "flex", flexDirection: "column", gap: 20 }}>
      <div style={{ ...GROUP, gap: 10 }}>
        <InviteRung />
        {hubChoice ? <HubChoice /> : null}
      </div>
      <FleetResetRung meshJoin={meshJoin} provider={provider} />
    </div>
  );
}
