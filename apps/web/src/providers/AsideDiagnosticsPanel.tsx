// Settings > Providers > Aside > Details: non-secret diagnostics, read-only CLI discovery, and
// Remote Control folder grant management (progressive disclosure, 0.5px hairlines, silent defaults).
import "../i18n/groups/providers.ts";
import { useState } from "react";
import { confirmDialog } from "../surfaces.ts";
import { useWebT } from "../i18n/index.ts";
import { useSettingsMachineScope } from "../settings/settingsScope.tsx";
import { useProvidersMachine } from "./context.tsx";
import {
  refreshAsideDiagnostics,
  revokeAsideFolderGrant,
  useAsideDiagnostics,
  type AsideFolderGrant,
} from "./asideDiagnosticsStore.ts";
import { Button, Chevron, ErrorLine, FAINT, INK, LINE, LinkButton, MUTED, Row, text } from "./ui.tsx";

export interface AsideDiagnosticsPanelProps {
  readonly instanceId: string;
  readonly config: readonly string[];
  readonly busy: boolean;
  readonly patch: (key: string, body: { config?: Record<string, string | null> }) => Promise<boolean>;
}

const HAIRLINE_TOP = {
  borderTop: `var(--hairline-width, 1px) solid ${LINE}`,
  paddingTop: 10,
  marginTop: 4,
};

export const MONO_VALUE = {
  fontFamily: "ui-monospace, Menlo, monospace",
  fontSize: 12,
  lineHeight: "17px",
  overflowWrap: "anywhere" as const,
  wordBreak: "normal" as const,
};

/** The other machine whose Aside these settings are for, or null for this one. */
export function useAsideMachineId(): string | null {
  const scopeCtx = useSettingsMachineScope();
  const providerMachine = useProvidersMachine();
  return scopeCtx?.scope.kind === "environment" && !scopeCtx.scope.isLocal
    ? (scopeCtx.scope.remoteMachine?.nodeId ?? null)
    : (providerMachine?.nodeId ?? null);
}

export function AsideDiagnosticsPanel({ instanceId, config, busy, patch }: AsideDiagnosticsPanelProps) {
  const tr = useWebT();
  const remoteMachineId = useAsideMachineId();

  const [open, setOpen] = useState(false);
  const [scopeInstance, setScopeInstance] = useState(instanceId);
  if (scopeInstance !== instanceId) {
    setScopeInstance(instanceId);
    setOpen(false);
  }

  const configSig = [...config].sort().join(",");
  const { key, snapshot } = useAsideDiagnostics(instanceId, remoteMachineId, configSig, open);
  const data = snapshot.data;
  const revoking = snapshot.revokingPath !== null;
  const disabled = busy || revoking;

  const omittedCount = data?.folderGrantsOmitted ?? 0;
  const totalGrantCount = (data?.folderGrants.length ?? 0) + omittedCount;
  const summaryBits = [
    data?.grantsAvailable
      ? tr("providers.aside.folderGrants.count", { count: totalGrantCount })
      : null,
    data?.config.preferredTransport === "remote_control"
      ? tr("providers.aside.diagnostics.transportRemote")
      : data
        ? tr("providers.aside.diagnostics.transportCli")
        : null,
  ]
    .filter(Boolean)
    .join(" · ");

  const onRevoke = async (grant: AsideFolderGrant) => {
    const confirmed = await confirmDialog(
      tr("providers.aside.folderGrants.revokeConfirm", { path: grant.path }),
      { variant: "destructive", initialFocus: "cancel" },
    );
    if (!confirmed) return;
    await revokeAsideFolderGrant(key, instanceId, remoteMachineId, grant, data?.remoteHostId);
  };

  return (
    <div
      data-aside-diagnostics=""
      style={{
        display: "flex",
        flexDirection: "column",
        gap: 10,
        ...HAIRLINE_TOP,
        ...(open
          ? { borderBottom: `var(--hairline-width, 1px) solid ${LINE}`, paddingBottom: 12 }
          : {}),
      }}
    >
      <div style={{ alignItems: "center", display: "flex", gap: 8, justifyContent: "space-between", minHeight: 28 }}>
        <LinkButton onClick={() => setOpen((prev) => !prev)} expanded={open}>
          <Chevron open={open} />
          <span style={{ ...text(13, INK, 500), whiteSpace: "nowrap" }}>
            {tr("providers.aside.diagnostics.title")}
          </span>
          {summaryBits ? (
            <span style={{ ...text(12, FAINT), fontVariantNumeric: "tabular-nums" }}>{summaryBits}</span>
          ) : null}
        </LinkButton>
        {open ? (
          <Button
            actionId="aside-diagnostics-refresh"
            disabled={disabled || snapshot.status === "loading"}
            onClick={() => void refreshAsideDiagnostics(key, instanceId, remoteMachineId)}
          >
            {tr("providers.aside.diagnostics.refresh")}
          </Button>
        ) : null}
      </div>

      {open ? (
        <div style={{ display: "flex", flexDirection: "column", gap: 10, paddingLeft: 22 }}>
          {snapshot.status === "loading" && !data ? (
            <span style={text(12, FAINT)}>{tr("providers.aside.diagnostics.loading")}</span>
          ) : null}

          {snapshot.errorMessage ? (
            <div style={{ alignItems: "center", display: "flex", gap: 8, justifyContent: "space-between" }}>
              <ErrorLine error={snapshot.errorMessage} />
              <Button
                disabled={disabled}
                onClick={() => void refreshAsideDiagnostics(key, instanceId, remoteMachineId)}
              >
                {tr("providers.action.retry")}
              </Button>
            </div>
          ) : null}

          {data ? (
            <>
              <Row label={tr("providers.aside.diagnostics.transport")}>
                <span style={text(13, INK)}>
                  {data.config.preferredTransport === "remote_control"
                    ? tr("providers.aside.diagnostics.transportRemote")
                    : tr("providers.aside.diagnostics.transportCli")}
                </span>
              </Row>

              <Row label={tr("providers.aside.apiUrl")}>
                <span data-aside-diag-api-url="" style={{ ...MONO_VALUE, color: INK }}>
                  {data.config.apiUrl}
                </span>
              </Row>

              <Row label={tr("providers.aside.account")}>
                <span data-aside-diag-account="" style={text(13, data.config.account ? INK : FAINT)}>
                  {data.config.account ?? tr("providers.aside.diagnostics.defaultValue")}
                </span>
              </Row>

              <Row label={tr("providers.aside.profile")}>
                <span data-aside-diag-profile="" style={text(13, data.config.profile ? INK : FAINT)}>
                  {data.config.profile ?? tr("providers.aside.diagnostics.defaultValue")}
                </span>
              </Row>

              <Row label={tr("providers.aside.host")}>
                <span data-aside-diag-host="" style={text(13, data.config.host ? INK : FAINT)}>
                  {data.config.host ?? tr("providers.aside.diagnostics.defaultValue")}
                </span>
              </Row>

              {data.accounts.length > 0 ? (
                <Row label={tr("providers.aside.diagnostics.discoveredAccounts")}>
                  <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                    {data.accounts.map((acct) => (
                      <div
                        key={acct.selector}
                        data-aside-discovered-account={acct.selector}
                        style={{ alignItems: "center", display: "flex", gap: 8, justifyContent: "space-between" }}
                      >
                        <span style={{ ...text(12, INK), overflowWrap: "anywhere", wordBreak: "normal" }}>
                          <span style={{ fontWeight: 500 }}>{acct.label}</span>
                          {" · "}
                          <span style={{ ...MONO_VALUE, color: MUTED }}>{acct.selector}</span>
                          {acct.subscriptionPlan ? (
                            <span style={{ color: FAINT }}>{" · "}{acct.subscriptionPlan}</span>
                          ) : null}
                        </span>
                        {data.config.account !== acct.selector ? (
                          <Button
                            disabled={disabled}
                            label={tr("providers.aside.diagnostics.applySelection", { value: acct.selector })}
                            onClick={() => void patch("aside-diag-account", { config: { asideAccount: acct.selector } })}
                          >
                            {tr("providers.action.set")}
                          </Button>
                        ) : null}
                      </div>
                    ))}
                  </div>
                </Row>
              ) : null}

              {data.hosts.length > 0 ? (
                <Row label={tr("providers.aside.diagnostics.discoveredHosts")}>
                  <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                    {data.hosts.map((host) => (
                      <div
                        key={host.id}
                        data-aside-discovered-host={host.id}
                        style={{ alignItems: "center", display: "flex", gap: 8, justifyContent: "space-between" }}
                      >
                        <span style={{ ...text(12, INK), overflowWrap: "anywhere", wordBreak: "normal" }}>
                          <span style={{ fontWeight: 500 }}>{host.label}</span>
                          {" · "}
                          <span style={{ color: FAINT }}>
                            {host.online
                              ? tr("providers.aside.diagnostics.hostOnline")
                              : tr("providers.aside.diagnostics.hostOffline")}
                          </span>
                        </span>
                        {data.config.host !== host.id ? (
                          <Button
                            disabled={disabled}
                            label={tr("providers.aside.diagnostics.applySelection", { value: host.id })}
                            onClick={() => void patch("aside-diag-host", { config: { asideHost: host.id } })}
                          >
                            {tr("providers.action.set")}
                          </Button>
                        ) : null}
                      </div>
                    ))}
                  </div>
                </Row>
              ) : null}

              {data.profiles.length > 0 ? (
                <Row label={tr("providers.aside.diagnostics.discoveredProfiles")}>
                  <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                    {data.profiles.map((prof) => (
                      <div
                        key={prof.profileId}
                        data-aside-discovered-profile={prof.profileId}
                        style={{ alignItems: "center", display: "flex", gap: 8, justifyContent: "space-between" }}
                      >
                        <span style={{ ...text(12, INK), overflowWrap: "anywhere", wordBreak: "normal" }}>
                          <span style={{ fontWeight: 500 }}>{prof.label}</span>
                          {prof.connected ? (
                            <span style={{ color: FAINT }}>
                              {" · "}{tr("providers.aside.diagnostics.profileConnected")}
                            </span>
                          ) : null}
                        </span>
                        {data.config.profile !== prof.profileId ? (
                          <Button
                            disabled={disabled}
                            label={tr("providers.aside.diagnostics.applySelection", { value: prof.profileId })}
                            onClick={() => void patch("aside-diag-profile", { config: { asideProfile: prof.profileId } })}
                          >
                            {tr("providers.action.set")}
                          </Button>
                        ) : null}
                      </div>
                    ))}
                  </div>
                </Row>
              ) : null}

              <div style={{ ...HAIRLINE_TOP, display: "flex", flexDirection: "column", gap: 8 }}>
                <Row label={tr("providers.aside.folderGrants.title")}>
                  <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
                    {!data.config.hasApiToken ? (
                      <span style={text(12, FAINT)}>{tr("providers.aside.folderGrants.needsToken")}</span>
                    ) : data.grantsError ? (
                      <ErrorLine error={data.grantsError} />
                    ) : data.folderGrants.length === 0 && omittedCount === 0 ? (
                      <span style={text(12, FAINT)}>{tr("providers.aside.folderGrants.empty")}</span>
                    ) : (
                      <>
                        {data.folderGrants.map((grant) => {
                          const isRevoking = snapshot.revokingPath === grant.path;
                          return (
                            <div
                              key={grant.grantId ?? grant.path}
                              data-aside-folder-grant={grant.path}
                              style={{ alignItems: "center", display: "flex", gap: 8, justifyContent: "space-between" }}
                            >
                              <div style={{ display: "flex", flexDirection: "column", gap: 2, minWidth: 0 }}>
                                <span style={{ ...MONO_VALUE, color: INK }}>{grant.path}</span>
                                {grant.scope ? <span style={text(12, FAINT)}>{grant.scope}</span> : null}
                              </div>
                              <Button
                                danger
                                actionId="aside-revoke-folder-grant"
                                disabled={disabled}
                                label={tr("providers.aside.folderGrants.revokeAria", { path: grant.path })}
                                onClick={() => void onRevoke(grant)}
                              >
                                {isRevoking
                                  ? tr("providers.aside.folderGrants.revoking")
                                  : tr("providers.aside.folderGrants.revoke")}
                              </Button>
                            </div>
                          );
                        })}
                        {omittedCount > 0 ? (
                          <span data-aside-folder-grants-omitted="" style={text(12, FAINT)}>
                            {tr("providers.aside.folderGrants.omitted", { count: omittedCount })}
                          </span>
                        ) : null}
                      </>
                    )}
                    <ErrorLine error={snapshot.revokeError} />
                  </div>
                </Row>
              </div>

              {data.discoveryErrors && data.discoveryErrors.length > 0 ? (
                <div data-aside-discovery-errors="" style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                  {data.discoveryErrors.map((err) => (
                    <span key={err.scope} style={text(12, FAINT)}>
                      {tr("providers.aside.diagnostics.discoveryWarning", {
                        scope: err.scope,
                        message: err.message,
                      })}
                    </span>
                  ))}
                </div>
              ) : null}
            </>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}
