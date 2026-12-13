// M5 Band 3 — Remote MCP Connect (Fleet -> Routing Band 3 + shared /settings/machines?subpage=relay).
// Strictly follows #363 wire contracts & #364 /dev-design spec (flat surfaces, 1px hairline borders,
// zero FAINT on readable copy, zero chromatic button fills, zero gradients/shadows/accent bars).
import { useState, type CSSProperties, type FormEvent } from "react";
import { confirmDialog } from "../surfaces.ts";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { formatFleetErrorMessage } from "./fleetErrorFormat.ts";
import "../motion/microMotion.css";
import { isHostedBrowserOrigin, useHostedWorkspaceStore } from "../hosted/hostedRuntime.ts";
import { StatusPill, type PillTone } from "../settings/projects/styles.tsx";
import {
  CheckIcon,
  CircleAlertIcon,
  CopyIcon,
  RefreshCwIcon,
  ShieldCheckIcon,
} from "../solarEntry.ts";
import {
  buildMcpClientJsonSnippet,
  createRemoteMcpClientToken,
  disconnectAndRevokeAllRemoteMcp,
  refreshRemoteMcpStatus,
  remoteMcpTargetGeneration,
  revokeRemoteMcpClientToken,
  updateRemoteMcpSettings,
  useRemoteMcpStatus,
  type RemoteMcpGrantRow,
  type RemoteMcpMintResult,
  type RemoteMcpScope,
  type RemoteMcpState,
  type RemoteMcpStoreSnapshot,
  type RemoteMcpTtlDays,
} from "./remoteMcpClient.ts";
import { useImeSafeFormProps } from "../ui-state/imeForm.ts";

export interface RemoteMcpConnectBandProps {
  /** Optional snapshot override for isolated tests / deterministic preview scenes. */
  readonly statusOverride?: RemoteMcpStoreSnapshot;
  /** True when viewing from a remote browser session: mutations are permanently locked local-only (§6.9). */
  readonly isRemoteSession?: boolean;
  /** Optional initial revealed token for deterministic visual-audit preview scenes. */
  readonly initialRevealedToken?: RemoteMcpMintResult | null;
}

const FONT = '"SF Pro", system-ui, sans-serif';
const MONO = "ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace";
const INK = "var(--goat2-ink, #0D0D0D)";
const PRIMARY_INK = "var(--goat2-primary-ink, #FFFFFF)";
const MUTED = "var(--goat2-muted, #5D5D5D)";
const BORDER = "var(--goat2-border, #ECECEC)";
const INPUT_BORDER = "var(--goat2-input-border, #DFDFDF)";
const SURFACE = "var(--goat2-surface, #FFFFFF)";
const SURFACE_SUBTLE = "var(--goat2-surface-subtle, #FAFAFA)";
const SEG_TRACK = "var(--goat2-seg-track, #F3F3F3)";
const SEG_ACTIVE = "var(--goat2-seg-active, #FFFFFF)";
const DANGER = "var(--goat2-danger, #D83A3A)";
const DANGER_BORDER = "var(--goat2-danger-border, #F2C9C9)";

const BAND_STYLE: CSSProperties = {
  backgroundColor: SURFACE,
  border: `1px solid ${BORDER}`,
  borderRadius: 12,
  padding: 18,
  display: "flex",
  flexDirection: "column",
  gap: 14,
  boxSizing: "border-box",
  width: "100%",
};

const CALLOUT_FLAT: CSSProperties = {
  backgroundColor: SURFACE_SUBTLE,
  border: `1px solid ${BORDER}`,
  borderRadius: 8,
  padding: "10px 12px",
  display: "flex",
  alignItems: "flex-start",
  gap: 8,
  fontFamily: FONT,
  fontSize: 12,
  lineHeight: "17px",
  color: MUTED,
};

const CAUTION_FLAT: CSSProperties = {
  backgroundColor: SURFACE_SUBTLE,
  border: `1px solid ${DANGER_BORDER}`,
  borderRadius: 8,
  padding: "10px 12px",
  display: "flex",
  flexDirection: "column",
  gap: 8,
  fontFamily: FONT,
  fontSize: 12,
  lineHeight: "17px",
  color: INK,
};

const ALERT_FLAT: CSSProperties = {
  backgroundColor: SURFACE_SUBTLE,
  border: `1px solid ${DANGER_BORDER}`,
  borderRadius: 8,
  padding: "8px 12px",
  fontFamily: FONT,
  fontSize: 12,
  lineHeight: "17px",
  color: DANGER,
};

const ROW_BETWEEN: CSSProperties = {
  display: "flex",
  alignItems: "center",
  justifyContent: "space-between",
  gap: 12,
  flexWrap: "wrap",
};

const SECONDARY_BTN: CSSProperties = {
  display: "inline-flex",
  alignItems: "center",
  justifyContent: "center",
  gap: 6,
  minHeight: 32,
  padding: "5px 12px",
  borderRadius: 8,
  border: `1px solid ${INPUT_BORDER}`,
  backgroundColor: SURFACE,
  color: INK,
  fontFamily: FONT,
  fontSize: 12,
  fontWeight: 500,
  cursor: "pointer",
};

const PRIMARY_BTN: CSSProperties = {
  ...SECONDARY_BTN,
  border: `1px solid ${INK}`,
  backgroundColor: INK,
  color: PRIMARY_INK,
  fontWeight: 600,
};

const DANGER_BTN: CSSProperties = {
  ...SECONDARY_BTN,
  border: `1px solid ${DANGER_BORDER}`,
  color: DANGER,
};

const INPUT_STYLE: CSSProperties = {
  width: "100%",
  height: 34,
  minHeight: 34,
  padding: "6px 10px",
  borderRadius: 8,
  border: `1px solid ${INPUT_BORDER}`,
  backgroundColor: SURFACE,
  color: INK,
  fontFamily: FONT,
  fontSize: 12,
  boxSizing: "border-box",
};

const MONO_FIELD: CSSProperties = {
  flex: "1 1 220px",
  minWidth: 0,
  padding: "7px 10px",
  borderRadius: 8,
  border: `1px solid ${BORDER}`,
  backgroundColor: SURFACE_SUBTLE,
  color: INK,
  fontFamily: MONO,
  fontSize: 12,
  fontVariantNumeric: "tabular-nums",
  overflowWrap: "anywhere",
  userSelect: "all",
};

const SEG_GROUP: CSSProperties = {
  display: "inline-flex",
  flexWrap: "wrap",
  gap: 2,
  padding: 3,
  borderRadius: 9,
  backgroundColor: SEG_TRACK,
  border: `1px solid ${BORDER}`,
  maxWidth: "100%",
};

const SCOPES: ReadonlyArray<{ readonly value: RemoteMcpScope; readonly labelKey: WebTranslationKey }> = [
  { value: "mcp:read", labelKey: "fleet.remoteMcp.scopeRead" },
  { value: "mcp:read mcp:act", labelKey: "fleet.remoteMcp.scopeStandard" },
  { value: "mcp:full", labelKey: "fleet.remoteMcp.scopeFull" },
];

const TTL_OPTIONS: ReadonlyArray<RemoteMcpTtlDays> = [7, 30, 90];

function statusMeta(state: RemoteMcpState): { readonly tone: PillTone; readonly labelKey: WebTranslationKey } {
  switch (state) {
    case "connected":
      return { tone: "ready", labelKey: "fleet.remoteMcp.stateConnected" };
    case "connecting":
      return { tone: "warn", labelKey: "fleet.remoteMcp.stateConnecting" };
    case "error":
      return { tone: "warn", labelKey: "fleet.remoteMcp.stateDegraded" };
    case "off":
      return { tone: "muted", labelKey: "fleet.remoteMcp.stateOff" };
  }
}

function scopeLabelKey(scope: RemoteMcpScope): WebTranslationKey {
  if (scope === "mcp:full") return "fleet.remoteMcp.scopeFull";
  if (scope === "mcp:read mcp:act") return "fleet.remoteMcp.scopeStandard";
  return "fleet.remoteMcp.scopeRead";
}

function scopeSummaryKey(scope: RemoteMcpScope): WebTranslationKey {
  if (scope === "mcp:full") return "fleet.remoteMcp.scopeFullDesc";
  if (scope === "mcp:read mcp:act") return "fleet.remoteMcp.scopeStandardDesc";
  return "fleet.remoteMcp.scopeReadDesc";
}

function formatDateCompact(ms: number | null, neverLabel: string): string {
  if (!ms || ms <= 0) return neverLabel;
  try {
    return new Date(ms).toISOString().slice(0, 10);
  } catch {
    return neverLabel;
  }
}

async function copyText(text: string): Promise<boolean> {
  try {
    if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(text);
      return true;
    }
  } catch {
    // Ignore clipboard rejection in restricted contexts.
  }
  return false;
}

export function RemoteMcpConnectBand({
  statusOverride,
  isRemoteSession,
  initialRevealedToken = null,
}: RemoteMcpConnectBandProps) {
  const imeForm = useImeSafeFormProps();
  const tr = useWebT();
  const live = useRemoteMcpStatus();
  const hostedActive = useHostedWorkspaceStore((snapshot) => snapshot.active);
  const effectiveRemoteSession = isRemoteSession ?? (isHostedBrowserOrigin() || hostedActive);
  const snap = statusOverride ?? live;
  const data = snap.data;

  const [selectedScope, setSelectedScope] = useState<RemoteMcpScope | null>(null);
  const [confirmAutonomous, setConfirmAutonomous] = useState(false);
  const [labelInput, setLabelInput] = useState("");
  const [ttlDays, setTtlDays] = useState<RemoteMcpTtlDays>(30);
  const [revealed, setRevealed] = useState<RemoteMcpMintResult | null>(initialRevealedToken);
  const [copiedKey, setCopiedKey] = useState<string | null>(null);
  const [formError, setFormError] = useState<string | null>(null);

  const enabled = data?.enabled === true;
  const state: RemoteMcpState = data?.state ?? "off";
  const scope: RemoteMcpScope = selectedScope ?? data?.defaultScope ?? "mcp:read";
  const endpoint = data?.mcpEndpoint ?? null;
  const grants: ReadonlyArray<RemoteMcpGrantRow> = data?.grants ?? [];
  const meta = statusMeta(state);
  const mutationsLocked = effectiveRemoteSession || snap.saving;
  const mintDisabled =
    mutationsLocked ||
    !enabled ||
    labelInput.trim().length === 0 ||
    (scope === "mcp:full" && !confirmAutonomous);

  const handleToggleEnabled = async () => {
    if (mutationsLocked) return;
    setFormError(null);
    try {
      await updateRemoteMcpSettings({ enabled: !enabled });
    } catch (err) {
      setFormError(err instanceof Error ? err.message : tr("fleet.remoteMcp.saveError"));
    }
  };

  const handleSelectScope = (next: RemoteMcpScope) => {
    if (effectiveRemoteSession) return;
    setSelectedScope(next);
    if (next !== "mcp:full") setConfirmAutonomous(false);
    setFormError(null);
  };

  const handleCopy = async (key: string, value: string) => {
    const ok = await copyText(value);
    if (ok) setCopiedKey(key);
  };

  const handleCreateToken = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (effectiveRemoteSession || !enabled) return;
    const trimmed = labelInput.trim();
    if (trimmed.length === 0 || trimmed.length > 64) {
      setFormError(tr("fleet.remoteMcp.labelError"));
      return;
    }
    if (scope === "mcp:full" && !confirmAutonomous) {
      setFormError(tr("fleet.remoteMcp.confirmAutonomousRequired"));
      return;
    }
    setFormError(null);
    try {
      const minted = await createRemoteMcpClientToken({
        label: trimmed,
        scope,
        ttlDays,
        ...(scope === "mcp:full" ? { confirmAutonomous: true } : {}),
      });
      if (minted) {
        setRevealed(minted);
        setLabelInput("");
        setConfirmAutonomous(false);
        setCopiedKey(null);
      }
    } catch (err) {
      setFormError(err instanceof Error ? err.message : tr("fleet.remoteMcp.mintError"));
    }
  };

  const handleRevokeOne = async (grant: RemoteMcpGrantRow) => {
    if (mutationsLocked) return;
    // The machine this was asked for: another machine chosen (or gone) while confirming stops it.
    const target = remoteMcpTargetGeneration();
    const confirmed = await confirmDialog(
      tr("fleet.remoteMcp.revokeConfirm", { label: grant.label }),
      { variant: "destructive" },
    );
    if (!confirmed || target !== remoteMcpTargetGeneration()) return;
    setFormError(null);
    try {
      await revokeRemoteMcpClientToken(grant.grantId);
      if (revealed?.grant.grantId === grant.grantId) setRevealed(null);
    } catch (err) {
      setFormError(err instanceof Error ? err.message : tr("fleet.remoteMcp.revokeError"));
    }
  };

  const handleRevokeAll = async () => {
    if (mutationsLocked) return;
    const target = remoteMcpTargetGeneration();
    const confirmed = await confirmDialog(tr("fleet.remoteMcp.revokeAllConfirm"), {
      variant: "destructive",
    });
    if (!confirmed || target !== remoteMcpTargetGeneration()) return;
    setFormError(null);
    try {
      await disconnectAndRevokeAllRemoteMcp();
      setRevealed(null);
    } catch (err) {
      setFormError(err instanceof Error ? err.message : tr("fleet.remoteMcp.revokeError"));
    }
  };

  return (
    <section
      aria-label={tr("fleet.remoteMcp.title")}
      data-remote-mcp-band=""
      style={BAND_STYLE}
    >
      {/* Header + Opt-In Switch */}
      <div style={ROW_BETWEEN}>
        <div style={{ display: "flex", flexDirection: "column", gap: 4, minWidth: 0 }}>
          <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
            <h2 style={{ margin: 0, fontFamily: FONT, fontSize: 15, fontWeight: 600, color: INK }}>
              {tr("fleet.remoteMcp.title")}
            </h2>
            <StatusPill label={tr(meta.labelKey)} tone={meta.tone} dot />
          </div>
          <div style={{ fontFamily: FONT, fontSize: 12, color: MUTED }}>
            {tr("fleet.remoteMcp.subtitle")}
          </div>
        </div>
        <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
          <button
            type="button"
            role="switch"
            data-remote-mcp-switch=""
            aria-checked={enabled}
            aria-label={tr("fleet.remoteMcp.title")}
            disabled={mutationsLocked}
            onClick={() => void handleToggleEnabled()}
            style={{
              position: "relative",
              width: 40,
              height: 24,
              minWidth: 40,
              minHeight: 24,
              borderRadius: 999,
              border: `1px solid ${enabled ? INK : INPUT_BORDER}`,
              backgroundColor: enabled ? INK : "var(--goat2-surface-muted, #F3F3F3)",
              cursor: mutationsLocked ? "not-allowed" : "pointer",
              opacity: mutationsLocked ? 0.5 : 1,
              padding: 0,
              flexShrink: 0,
            }}
          >
            <span
              aria-hidden="true"
              style={{
                position: "absolute",
                top: 2,
                left: enabled ? 18 : 2,
                width: 18,
                height: 18,
                borderRadius: "50%",
                backgroundColor: enabled ? PRIMARY_INK : SURFACE,
                border: enabled ? "none" : `1px solid ${BORDER}`,
              }}
            />
          </button>
        </div>
      </div>

      {/* Honest TLS-vs-E2EE Disclosure (always visible) */}
      <div data-remote-mcp-tls-note="" style={CALLOUT_FLAT}>
        <ShieldCheckIcon size={14} style={{ color: MUTED, flexShrink: 0, marginTop: 1 }} />
        <span>{tr("fleet.remoteMcp.tlsDisclosure")}</span>
      </div>

      {/* Remote-Session Lock Notice (§6.9) */}
      {effectiveRemoteSession ? (
        <div data-remote-mcp-locked="" role="note" style={CALLOUT_FLAT}>
          <CircleAlertIcon size={14} style={{ color: MUTED, flexShrink: 0, marginTop: 1 }} />
          <span>{tr("fleet.remoteMcp.remoteLockedNote")}</span>
        </div>
      ) : null}

      {/* Loading Skeleton */}
      {snap.phase === "loading" && data === null ? (
        <div
          role="status"
          aria-busy="true"
          aria-label={tr("fleet.remoteMcp.loadingAria")}
          data-remote-mcp-loading=""
          style={{ display: "flex", flexDirection: "column", gap: 8 }}
        >
          <span className="sr-only">{tr("fleet.remoteMcp.loadingAria")}</span>
          <div data-goat-skeleton-delay="" aria-hidden="true" style={{ display: "flex", flexDirection: "column", gap: 8 }}>
            <div style={{ height: 34, borderRadius: 8, backgroundColor: SURFACE_SUBTLE, border: `1px solid ${BORDER}` }} />
            <div style={{ height: 34, borderRadius: 8, backgroundColor: SURFACE_SUBTLE, border: `1px solid ${BORDER}` }} />
          </div>
        </div>
      ) : null}

      {/* Probe / Fetch Error */}
      {snap.error ? (
        <div role="alert" data-remote-mcp-error="" style={{ ...ALERT_FLAT, ...ROW_BETWEEN }}>
          <span>{formatFleetErrorMessage(snap.error)}</span>
          <button
            type="button"
            onClick={() => void refreshRemoteMcpStatus()}
            style={SECONDARY_BTN}
          >
            <RefreshCwIcon size={12} />
            <span>{tr("fleet.routing.retryProbe")}</span>
          </button>
        </div>
      ) : null}

      {/* Off State Prompt */}
      {!enabled && snap.phase !== "loading" ? (
        <div data-remote-mcp-off-note="" style={{ fontFamily: FONT, fontSize: 12, color: MUTED }}>
          {tr("fleet.remoteMcp.offPrompt")}
        </div>
      ) : null}

      {/* Enabled Controls */}
      {enabled ? (
        <div style={{ display: "flex", flexDirection: "column", gap: 14, paddingTop: 10, borderTop: `1px solid ${BORDER}` }}>
          {/* Endpoint Copy Row */}
          {endpoint ? (
            <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
              <div style={{ fontFamily: FONT, fontSize: 12, fontWeight: 500, color: INK }}>
                {tr("fleet.remoteMcp.endpointLabel")}
              </div>
              <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
                <code data-remote-mcp-endpoint="" style={MONO_FIELD}>
                  {endpoint}
                </code>
                <button
                  type="button"
                  data-remote-mcp-copy-url=""
                  onClick={() => void handleCopy("url", endpoint)}
                  style={SECONDARY_BTN}
                >
                  {copiedKey === "url" ? <CheckIcon size={13} /> : <CopyIcon size={13} />}
                  <span>{copiedKey === "url" ? tr("fleet.remoteMcp.copied") : tr("fleet.remoteMcp.copyUrl")}</span>
                </button>
              </div>
            </div>
          ) : null}

          {/* 3-Level Scope Selector */}
          <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
            <div style={{ fontFamily: FONT, fontSize: 12, fontWeight: 500, color: INK }}>
              {tr("fleet.remoteMcp.scopeHeading")}
            </div>
            <div role="radiogroup" aria-label={tr("fleet.remoteMcp.scopeHeading")} style={SEG_GROUP}>
              {SCOPES.map((item) => {
                const active = scope === item.value;
                return (
                  <button
                    key={item.value}
                    type="button"
                    role="radio"
                    aria-checked={active}
                    data-remote-mcp-scope={item.value}
                    disabled={effectiveRemoteSession}
                    onClick={() => handleSelectScope(item.value)}
                    style={{
                      border: active ? `1px solid ${BORDER}` : "1px solid transparent",
                      borderRadius: 6,
                      padding: "6px 10px",
                      minHeight: 30,
                      backgroundColor: active ? SEG_ACTIVE : "transparent",
                      color: active ? INK : MUTED,
                      fontFamily: FONT,
                      fontSize: 12,
                      fontWeight: active ? 600 : 500,
                      cursor: effectiveRemoteSession ? "not-allowed" : "pointer",
                    }}
                  >
                    {tr(item.labelKey)}
                  </button>
                );
              })}
            </div>
            <div style={{ fontFamily: FONT, fontSize: 12, color: MUTED }}>
              {tr(scopeSummaryKey(scope))}
            </div>

            {scope === "mcp:full" ? (
              <div data-remote-mcp-full-caution="" style={CAUTION_FLAT}>
                <div style={{ display: "flex", alignItems: "flex-start", gap: 8 }}>
                  <CircleAlertIcon size={14} style={{ color: DANGER, flexShrink: 0, marginTop: 1 }} />
                  <span>{tr("fleet.remoteMcp.fullCaution")}</span>
                </div>
                <label
                  style={{
                    display: "inline-flex",
                    alignItems: "center",
                    gap: 8,
                    fontFamily: FONT,
                    fontSize: 12,
                    fontWeight: 500,
                    color: INK,
                    cursor: effectiveRemoteSession ? "not-allowed" : "pointer",
                  }}
                >
                  <input
                    type="checkbox"
                    data-remote-mcp-confirm-full=""
                    checked={confirmAutonomous}
                    disabled={effectiveRemoteSession}
                    onChange={(e) => {
                      setConfirmAutonomous(e.target.checked);
                      if (formError) setFormError(null);
                    }}
                  />
                  <span>{tr("fleet.remoteMcp.confirmAutonomousLabel")}</span>
                </label>
              </div>
            ) : null}
          </div>

          {/* 1-Time PAT Creator Form */}
          <form {...imeForm}
            data-remote-mcp-mint-form=""
            onSubmit={(e) => void handleCreateToken(e)}
            style={{ display: "flex", flexDirection: "column", gap: 8 }}
          >
            <div style={{ display: "flex", alignItems: "flex-end", gap: 8, flexWrap: "wrap" }}>
              <div style={{ display: "flex", flexDirection: "column", gap: 4, flex: "1 1 200px", minWidth: 160 }}>
                <label htmlFor="remote-mcp-label-input" style={{ fontFamily: FONT, fontSize: 12, fontWeight: 500, color: INK }}>
                  {tr("fleet.remoteMcp.clientLabel")}
                </label>
                <input
                  id="remote-mcp-label-input"
                  data-remote-mcp-label-input=""
                  type="text"
                  maxLength={64}
                  autoComplete="off"
                  placeholder={tr("fleet.remoteMcp.clientLabelPlaceholder")}
                  disabled={mutationsLocked}
                  value={labelInput}
                  onChange={(e) => {
                    setLabelInput(e.target.value);
                    if (formError) setFormError(null);
                  }}
                  style={INPUT_STYLE}
                />
              </div>

              <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                <label htmlFor="remote-mcp-ttl-select" style={{ fontFamily: FONT, fontSize: 12, fontWeight: 500, color: INK }}>
                  {tr("fleet.remoteMcp.expiryLabel")}
                </label>
                <select
                  className="goat2-select"
                  id="remote-mcp-ttl-select"
                  data-remote-mcp-ttl-select=""
                  disabled={mutationsLocked}
                  value={ttlDays}
                  onChange={(e) => {
                    const parsed = Number.parseInt(e.target.value, 10);
                    if (parsed === 7 || parsed === 30 || parsed === 90) setTtlDays(parsed);
                  }}
                  style={{
                    minHeight: 34,
                    padding: "6px 28px 6px 10px",
                    borderRadius: 8,
                    border: `1px solid ${INPUT_BORDER}`,
                    backgroundColor: SURFACE,
                    color: INK,
                    fontFamily: FONT,
                    fontSize: 12,
                  }}
                >
                  {TTL_OPTIONS.map((days) => (
                    <option key={days} value={days}>
                      {tr("fleet.remoteMcp.ttlDays", { days })}
                    </option>
                  ))}
                </select>
              </div>

              <button
                type="submit"
                data-remote-mcp-create-btn=""
                disabled={mintDisabled}
                style={{
                  ...PRIMARY_BTN,
                  opacity: mintDisabled ? 0.45 : 1,
                  cursor: mintDisabled ? "not-allowed" : "pointer",
                }}
              >
                {tr("fleet.remoteMcp.createToken")}
              </button>
            </div>

            {formError ? (
              <div role="alert" data-remote-mcp-form-error="" style={ALERT_FLAT}>
                {formError}
              </div>
            ) : null}
          </form>

          {/* One-Time Token Reveal Box (memory-only, cleared on Done) */}
          {revealed ? (
            <div
              role="region"
              aria-live="polite"
              aria-label={tr("fleet.remoteMcp.tokenRevealTitle")}
              data-remote-mcp-token-reveal=""
              style={{
                backgroundColor: SURFACE_SUBTLE,
                border: `1px solid ${BORDER}`,
                borderRadius: 10,
                padding: 12,
                display: "flex",
                flexDirection: "column",
                gap: 10,
              }}
            >
              <div style={ROW_BETWEEN}>
                <span style={{ fontFamily: FONT, fontSize: 12, fontWeight: 600, color: INK }}>
                  {tr("fleet.remoteMcp.tokenShownOnce")}
                </span>
                <button
                  type="button"
                  data-remote-mcp-reveal-done=""
                  onClick={() => {
                    setRevealed(null);
                    setCopiedKey(null);
                  }}
                  style={SECONDARY_BTN}
                >
                  {tr("fleet.remoteMcp.done")}
                </button>
              </div>
              <code data-remote-mcp-revealed-token="" style={MONO_FIELD}>
                {revealed.token}
              </code>
              <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
                <button
                  type="button"
                  data-remote-mcp-copy-bearer=""
                  onClick={() => void handleCopy("bearer", `Authorization: Bearer ${revealed.token}`)}
                  style={SECONDARY_BTN}
                >
                  {copiedKey === "bearer" ? <CheckIcon size={13} /> : <CopyIcon size={13} />}
                  <span>
                    {copiedKey === "bearer" ? tr("fleet.remoteMcp.copied") : tr("fleet.remoteMcp.copyBearer")}
                  </span>
                </button>
                <button
                  type="button"
                  data-remote-mcp-copy-json=""
                  onClick={() =>
                    void handleCopy(
                      "json",
                      buildMcpClientJsonSnippet(
                        endpoint ?? "https://mcp.trygoat.ai/m/<nodeId>/mcp",
                        revealed.token,
                      ),
                    )
                  }
                  style={SECONDARY_BTN}
                >
                  {copiedKey === "json" ? <CheckIcon size={13} /> : <CopyIcon size={13} />}
                  <span>
                    {copiedKey === "json" ? tr("fleet.remoteMcp.copied") : tr("fleet.remoteMcp.copyJson")}
                  </span>
                </button>
              </div>
            </div>
          ) : null}

          {/* Active Client Tokens List */}
          <div data-remote-mcp-grants="" style={{ display: "flex", flexDirection: "column", gap: 8, paddingTop: 10, borderTop: `1px solid ${BORDER}` }}>
            <div style={ROW_BETWEEN}>
              <span style={{ fontFamily: FONT, fontSize: 13, fontWeight: 600, color: INK, fontVariantNumeric: "tabular-nums" }}>
                {tr("fleet.remoteMcp.activeTokensHeader", { count: grants.length })}
              </span>
              {grants.length > 0 || enabled ? (
                <button
                  type="button"
                  data-remote-mcp-revoke-all=""
                  disabled={mutationsLocked}
                  onClick={() => void handleRevokeAll()}
                  style={{
                    ...DANGER_BTN,
                    opacity: mutationsLocked ? 0.5 : 1,
                    cursor: mutationsLocked ? "not-allowed" : "pointer",
                  }}
                >
                  {tr("fleet.remoteMcp.revokeAll")}
                </button>
              ) : null}
            </div>

            {grants.length === 0 ? (
              <div data-remote-mcp-empty-grants="" style={{ fontFamily: FONT, fontSize: 12, color: MUTED }}>
                {tr("fleet.remoteMcp.emptyGrants")}
              </div>
            ) : (
              <div style={{ display: "flex", flexDirection: "column" }}>
                {grants.map((grant, idx) => (
                  <div
                    key={grant.grantId}
                    data-remote-mcp-grant-row={grant.grantId}
                    style={{
                      display: "flex",
                      alignItems: "center",
                      justifyContent: "space-between",
                      gap: 10,
                      flexWrap: "wrap",
                      padding: "10px 0",
                      borderTop: idx === 0 ? `1px solid ${BORDER}` : `1px solid ${BORDER}`,
                    }}
                  >
                    <div style={{ display: "flex", flexDirection: "column", gap: 4, minWidth: 0, flex: "1 1 200px" }}>
                      <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
                        <span style={{ fontFamily: FONT, fontSize: 13, fontWeight: 500, color: INK }}>
                          {grant.label}
                        </span>
                        <StatusPill label={tr(scopeLabelKey(grant.scope))} tone="muted" />
                      </div>
                      <div
                        style={{
                          display: "flex",
                          alignItems: "center",
                          gap: 12,
                          flexWrap: "wrap",
                          fontFamily: MONO,
                          fontSize: 12,
                          fontVariantNumeric: "tabular-nums",
                          color: MUTED,
                        }}
                      >
                        <span>
                          {tr("fleet.remoteMcp.expiresAt", {
                            date: formatDateCompact(grant.expiresAtMs, tr("fleet.remoteMcp.never")),
                          })}
                        </span>
                        <span>
                          {tr("fleet.remoteMcp.lastSeen", {
                            date: formatDateCompact(grant.lastSeenAtMs, tr("fleet.remoteMcp.never")),
                          })}
                        </span>
                        <span>{tr("fleet.remoteMcp.callsCount", { count: grant.callCount })}</span>
                      </div>
                    </div>
                    <button
                      type="button"
                      data-remote-mcp-revoke={grant.grantId}
                      disabled={mutationsLocked}
                      onClick={() => void handleRevokeOne(grant)}
                      style={{
                        ...SECONDARY_BTN,
                        opacity: mutationsLocked ? 0.5 : 1,
                        cursor: mutationsLocked ? "not-allowed" : "pointer",
                      }}
                    >
                      {tr("fleet.remoteMcp.revoke")}
                    </button>
                  </div>
                ))}
              </div>
            )}
          </div>
        </div>
      ) : null}
    </section>
  );
}
