// First-run onboarding J4: Home dock admission card for approving or denying a joining machine.
import { useId } from "react";
import { useWebT } from "../i18n/index.ts";
import type { DiscoveredPeerSource } from "./OnboardingJoinPeer.tsx";
import {
  dangerButtonStyle,
  disabledStyle,
  dockCardStyle,
  dockHeadingStyle,
  eyebrowStyle,
  formatSasCode,
  headerStackStyle,
  insetPanelStyle,
  primaryButtonStyle,
  sasCodeTextStyle,
  sasPlateStyle,
  secondaryButtonStyle,
  subtitleStyle,
} from "./onboardingStyles.ts";

export interface HomeAdmissionRequest {
  readonly id: string;
  readonly machineName: string;
  readonly platform: string;
  /** How the request arrived; absent when the request does not say (a code join comes over LAN or Tailscale alike),
   * and the card then names no transport (issue 5540). */
  readonly source?: DiscoveredPeerSource | null;
  readonly sasCode: string;
  readonly accountEmail?: string | null;
  readonly fingerprint?: string | null;
}

export interface HomeAdmissionCardProps {
  readonly request: HomeAdmissionRequest;
  readonly pendingAction?: "allow" | "deny" | null | undefined;
  readonly onAllow: (requestId: string) => void;
  readonly onDeny: (requestId: string) => void;
  /** Puts the card aside without an answer; absent where it cannot be put aside. */
  readonly onLater?: (() => void) | undefined;
}

export function HomeAdmissionCard({
  request,
  pendingAction = null,
  onAllow,
  onDeny,
  onLater,
}: HomeAdmissionCardProps) {
  const webT = useWebT();
  const codeLabelId = useId();
  const busy = pendingAction !== null;
  const sourceLabel =
    request.source === "lan"
      ? webT("onboarding.j2.peerLanTag")
      : request.source === "tailnet"
        ? webT("onboarding.j2.peerTailnetTag")
        : request.source === "account"
          ? webT("onboarding.j2.peerAccountTag")
          : null;
  // A request with nothing to list (a code join: no platform, account or transport) shows no empty panel.
  const hasMeta = Boolean(request.platform || request.accountEmail || sourceLabel);
  const formattedCode =
    request.source === "account" && !/^\d{6}$/.test(request.sasCode.replace(/\s+/g, ""))
      ? request.sasCode
      : formatSasCode(request.sasCode);

  return (
    <section
      role="region"
      data-onboarding-surface="true"
      data-onboarding-step="j4"
      data-admission-request-id={request.id}
      aria-label={webT("onboarding.j4.eyebrow")}
      aria-busy={busy}
      style={dockCardStyle}
    >
      <header style={headerStackStyle}>
        <p style={eyebrowStyle}>{webT("onboarding.j4.eyebrow")}</p>
        <h2 style={dockHeadingStyle}>
          {webT("onboarding.j4.title", { machineName: request.machineName })}
        </h2>
        <p style={subtitleStyle}>
          {request.source === "account"
            ? webT("onboarding.j4.accountSubtitle")
            : webT("onboarding.j4.subtitle")}
        </p>
        {request.source === "account" ? <p data-admission-hint="" style={subtitleStyle}>{webT("authGate.recovery.admitHint")}</p> : null}
      </header>

      {hasMeta ? (
        <dl
          style={{
            ...insetPanelStyle,
            margin: 0,
            display: "grid",
            gridTemplateColumns: "auto 1fr",
            columnGap: 16,
            rowGap: 6,
            alignItems: "baseline",
          }}
        >
          {request.platform ? (
            <>
              <dt style={{ fontSize: 12, lineHeight: "16px", color: "var(--goat2-faint)" }}>
                {webT("onboarding.j4.metaPlatform")}
              </dt>
              <dd
                style={{
                  margin: 0,
                  fontSize: 13,
                  lineHeight: "18px",
                  fontWeight: 500,
                  color: "var(--goat2-ink)",
                  textAlign: "right",
                }}
              >
                {request.platform}
              </dd>
            </>
          ) : null}

          {request.accountEmail ? (
            <>
              <dt style={{ fontSize: 12, lineHeight: "16px", color: "var(--goat2-faint)" }}>
                {webT("onboarding.j4.metaAccount")}
              </dt>
              <dd
                style={{
                  margin: 0,
                  fontSize: 13,
                  lineHeight: "18px",
                  fontWeight: 500,
                  color: "var(--goat2-ink)",
                  textAlign: "right",
                  overflowWrap: "anywhere",
                }}
              >
                {request.accountEmail}
              </dd>
            </>
          ) : null}

          {sourceLabel ? (
            <>
              <dt style={{ fontSize: 12, lineHeight: "16px", color: "var(--goat2-faint)" }}>
                {webT("onboarding.j4.metaSource")}
              </dt>
              <dd
                style={{
                  margin: 0,
                  fontSize: 13,
                  lineHeight: "18px",
                  fontWeight: 500,
                  color: "var(--goat2-ink)",
                  textAlign: "right",
                }}
              >
                {sourceLabel}
              </dd>
            </>
          ) : null}
        </dl>
      ) : null}

      <div
        role="group"
        aria-labelledby={codeLabelId}
        data-admission-sas-plate="true"
        style={{ ...sasPlateStyle, paddingBlock: 12 }}
      >
        <span
          id={codeLabelId}
          style={{
            fontSize: 12,
            lineHeight: "16px",
            fontWeight: 500,
            color: "var(--goat2-muted)",
          }}
        >
          {webT("onboarding.j4.codeLabel")}
        </span>
        <output
          data-admission-sas-code="true"
          style={{ ...sasCodeTextStyle, fontSize: 24, lineHeight: "30px" }}
        >
          {formattedCode}
        </output>
        {request.fingerprint ? (
          <div
            data-admission-fingerprint="true"
            style={{
              fontFamily: "ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace",
              fontSize: 12,
              lineHeight: "16px",
              color: "var(--goat2-faint)",
              overflowWrap: "anywhere",
              textAlign: "center",
            }}
          >
            {request.fingerprint}
          </div>
        ) : null}
      </div>

      <div style={{ display: "flex", gap: 10 }}>
        {onLater ? (
          <button type="button" data-onboarding-btn="secondary" data-join-later="" onClick={onLater} style={{ ...secondaryButtonStyle, flex: "1 1 0%" }}>
            {webT("onboarding.j4.laterAction")}
          </button>
        ) : null}
        <button
          type="button"
          data-onboarding-btn="danger"
          data-admission-action="deny"
          disabled={busy}
          onClick={() => onDeny(request.id)}
          style={{ ...dangerButtonStyle, flex: "1 1 0%", ...disabledStyle(busy) }}
        >
          {pendingAction === "deny"
            ? webT("onboarding.j4.working")
            : webT("onboarding.j4.denyAction")}
        </button>

        <button
          type="button"
          data-onboarding-btn="primary"
          data-admission-action="allow"
          disabled={busy}
          onClick={() => onAllow(request.id)}
          style={{ ...primaryButtonStyle, flex: "1 1 0%", ...disabledStyle(busy) }}
        >
          {pendingAction === "allow"
            ? webT("onboarding.j4.working")
            : webT("onboarding.j4.allowAction")}
        </button>
      </div>
    </section>
  );
}
