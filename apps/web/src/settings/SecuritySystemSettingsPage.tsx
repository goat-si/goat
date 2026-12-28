// Settings › Security & System (System group): strict 720px single-column surface uniting
// #secrets, #agent-approvals, #os-permissions (consolidated macOS/Windows/Linux permissions), #developer, and #about.
import { useState, type ReactNode } from "react";
import type { MachineRef } from "@goat2/contracts-rs";
import { ScopedClientProvider, useHostSelector, useOptionalHostClient } from "../host/HostProvider.tsx";
import { useHostCapability } from "../host/hostCapabilityHook.ts";
import { machineScopedClient } from "../host/machineScopedClient.ts";
import { SettingsScopeSentence, useSettingsMachineScope } from "./settingsScope.tsx";
import { useWebT } from "../i18n/index.ts";
import { Button, MUTED, text } from "../providers/ui.tsx";
import { AgentApprovalsMain } from "../providers/AgentApprovalsSection.tsx";
import { AboutSettingsMain } from "./AboutSettingsPage.tsx";
import { DeveloperSettingsMain } from "./DeveloperSettingsPage.tsx";
import { PermissionsSettingsMain, permissionsAvailable } from "./PermissionsPage.tsx";
import { SecretsSettingsMain } from "./SecretsSettingsPage.tsx";
import { CertTrustSettingsCard } from "./CertTrustSettingsCard.tsx";
import { ChromiumSandboxCard } from "./ChromiumSandboxCard.tsx";
import { ForgetSecretValueOnFailure } from "./secrets/forgetOnFailure.ts";
import type { SecuritySystemTab } from "./SettingsMode.tsx";
import { SETTINGS_SINGLE_COLUMN_MAX_WIDTH, SettingsSegmentTabs } from "./SettingsPageShell.tsx";
import { CARD_STYLE } from "./projects/styles.tsx";

/** Secrets of another machine: these frames carry its machine (host_status remoteSecrets). */
const SECRET_COMMAND_TYPES: ReadonlySet<string> = new Set(["list_secrets", "create_secret", "rotate_secret", "revoke_secret", "secret_providers"]);

/** `openable`: this home host can open that machine's secrets now. `opened`: they are on screen already. */
interface RemoteScope { readonly machine: MachineRef | null; readonly label: string; readonly openable: boolean; readonly opened: boolean; readonly pending: boolean }

/**
 * The scoped machine when it is another one (null for this one). A lost connection makes the host's capabilities unknown
 * again, which is no answer: the scope stays as it was for the chosen machine, so an open form (whose secret value lives
 * nowhere else) stays on screen.
 */
function useRemoteScope(): RemoteScope | null {
  const scopeCtx = useSettingsMachineScope();
  const client = useOptionalHostClient();
  const capable = useHostCapability(client, "remoteSecrets");
  // Until this host says whether it scopes Settings to machines, the default may still turn out to be another one.
  const scoping = useHostCapability(client, "remoteSettings");
  const scope = scopeCtx?.scope;
  const resolve = (): RemoteScope | null => {
    // While the chosen machine resolves, nothing runs on this machine in its place; one that can't resolve shows a notice.
    if (scope?.kind === "loading") return { machine: null, label: scope.label, openable: false, opened: false, pending: true };
    if (scope?.kind === "unavailable") return { machine: null, label: scope.label, openable: false, opened: false, pending: false };
    if (scopeCtx && client !== null && scoping === null && scope?.kind === "environment" && scope.isLocal) {
      return { machine: null, label: scope.label, openable: false, opened: false, pending: true };
    }
    if (scope?.kind !== "environment" || scope.isLocal || !scope.remoteMachine) return null;
    const machine = scope.remoteMachine;
    return { machine, label: machine.name.trim() || machine.nodeId, openable: capable === true && scope.online, opened: false, pending: capable === null };
  };
  const now = resolve();
  const chosen = scopeCtx?.selectedMachineId ?? null;
  const [last, setLast] = useState<{ readonly client: typeof client; readonly chosen: string | null; readonly scope: RemoteScope | null } | null>(null);
  const kept = last !== null && last.client === client && last.chosen === chosen ? last : null;
  if (now?.pending) return kept ? kept.scope : now;
  const opened = now?.machine != null && (now.openable || (kept?.scope?.opened === true && kept.scope.machine?.nodeId === now.machine.nodeId));
  const settled = now && { ...now, opened };
  if (!kept || kept.scope?.machine?.nodeId !== settled?.machine?.nodeId || kept.scope?.label !== settled?.label ||
    kept.scope?.openable !== settled?.openable || kept.scope?.opened !== settled?.opened || (kept.scope === null) !== (settled === null)) {
    setLast({ client, chosen, scope: settled });
  }
  return settled;
}

function RemoteNote({ children, data }: { readonly children: ReactNode; readonly data: string }) {
  return (
    <div style={{ boxSizing: "border-box", marginInline: "auto", maxWidth: SETTINGS_SINGLE_COLUMN_MAX_WIDTH, padding: "16px 28px 0", width: "100%" }}>
      <div {...{ [data]: "" }} role="status" style={{ ...CARD_STYLE, ...text(13, MUTED), display: "flex", flexDirection: "column", gap: 10, alignItems: "flex-start" }}>
        {children}
      </div>
    </div>
  );
}

/** Another machine's secrets vault, through a client whose secret commands go to that machine. */
function RemoteSecrets({ machine, label }: { readonly machine: MachineRef; readonly label: string }) {
  const webT = useWebT();
  const base = useOptionalHostClient();
  const { nodeId, name } = machine;
  const [binding, setBinding] = useState(() =>
    base ? { base, nodeId, name, client: machineScopedClient(base, machine, SECRET_COMMAND_TYPES) } : null,
  );
  if (!base) {
    if (binding !== null) setBinding(null);
    return null;
  }
  let client = binding?.client ?? null;
  if (!binding || binding.base !== base || binding.nodeId !== nodeId || binding.name !== name) {
    client = machineScopedClient(base, { nodeId, name }, SECRET_COMMAND_TYPES);
    setBinding({ base, nodeId, name, client });
  }
  if (!client) return null;
  return (
    <ScopedClientProvider client={client}>
      <ForgetSecretValueOnFailure.Provider value={true}>
        <RemoteNote data="data-secrets-remote-on">{webT("settings.securitySystem.remoteSecretsOn", { machine: label })}</RemoteNote>
        <SecretsSettingsMain machineId={nodeId} />
      </ForgetSecretValueOnFailure.Provider>
    </ScopedClientProvider>
  );
}

/** The secrets of the machine Settings apply to. */
function ScopedSecrets({ scoped, children }: { readonly scoped: RemoteScope | null; readonly children?: ReactNode }) {
  const webT = useWebT();
  const connected = useHostSelector((s) => s.connection === "open", Object.is);
  if (scoped === null) return <><SecretsSettingsMain />{children}</>;
  if (scoped.pending) return <RemoteNote data="data-secrets-pending">{webT(connected ? "settings.scope.loadingEnvironment" : "thread.opening.notConnected")}</RemoteNote>;
  return (
    <>
      {scoped.openable ? null : <RemoteNote data="data-secrets-remote-unavailable">{webT("settings.securitySystem.remoteUnavailable", { machine: scoped.label })}</RemoteNote>}
      {scoped.opened && scoped.machine ? <RemoteSecrets key={scoped.machine.nodeId} machine={scoped.machine} label={scoped.label} /> : null}
    </>
  );
}

/** Dedicated Vault & Secrets page (/settings/secrets) with full remote-machine vault parity. */
export function VaultSecretsPage() {
  const scoped = useRemoteScope();
  return (
    <div
      data-settings-page="secrets"
      style={{
        display: "flex",
        flex: "1 1 0%",
        flexDirection: "column",
        minHeight: 0,
        minWidth: 0,
        overflow: "auto",
      }}
    >
      <div
        style={{
          boxSizing: "border-box",
          display: "flex",
          flexDirection: "column",
          marginInline: "auto",
          maxWidth: SETTINGS_SINGLE_COLUMN_MAX_WIDTH,
          padding: "20px 28px 0",
          width: "100%",
        }}
      >
        <SettingsScopeSentence compact />
      </div>
      <div id="secrets" style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", minWidth: 0 }}>
        <ScopedSecrets scoped={scoped} />
      </div>
    </div>
  );
}

export interface SecuritySystemSettingsMainProps {
  readonly tab?: SecuritySystemTab | undefined;
  readonly onSelectTab?: ((tab: SecuritySystemTab) => void) | undefined;
  readonly onOpenComputerUse?: (() => void) | undefined;
  readonly onOpenInbox?: (() => void) | undefined;
  readonly bots?: ReadonlyArray<{ readonly id: string; readonly name: string }> | undefined;
}

export function SecuritySystemSettingsMain({
  tab,
  onSelectTab,
  onOpenComputerUse,
  onOpenInbox,
  bots,
}: SecuritySystemSettingsMainProps = {}) {
  const webT = useWebT();
  const [localTab, setLocalTab] = useState<SecuritySystemTab>(tab ?? "secrets");
  const activeTab: SecuritySystemTab = tab ?? localTab;
  const osPermissionsSupported = permissionsAvailable();
  // Another machine: its secrets run there; its OS permissions show in Computer use; Developer and About stay this app's.
  const scoped = useRemoteScope();
  // A pending scope says so in the Secrets tab; the other tabs read as this machine's until it resolves.
  const remote = scoped?.pending ? null : scoped;

  const handleSelectTab = (next: SecuritySystemTab) => {
    setLocalTab(next);
    onSelectTab?.(next);
  };

  return (
    <div
      data-settings-page="security-system"
      data-security-system-tab={activeTab}
      style={{
        display: "flex",
        flex: "1 1 0%",
        flexDirection: "column",
        minHeight: 0,
        minWidth: 0,
        overflow: "auto",
      }}
    >
      <div
        style={{
          boxSizing: "border-box",
          display: "flex",
          flexDirection: "column",
          gap: 12,
          marginInline: "auto",
          maxWidth: SETTINGS_SINGLE_COLUMN_MAX_WIDTH,
          padding: "20px 28px 0",
          width: "100%",
        }}
      >
        <SettingsScopeSentence compact />
        <SettingsSegmentTabs
          dataGroup="security-system"
          ariaLabel={webT("settings.section.securitySystem")}
          activeId={activeTab}
          onSelect={handleSelectTab}
          tabs={[
            { id: "secrets", label: webT("settings.section.secrets") },
            { id: "agent-approvals", label: webT("settings.agentApprovals.title") },
            { id: "os-permissions", label: webT("settings.securitySystem.osPermissionsTitle") },
            { id: "developer", label: webT("settings.section.developer") },
            { id: "about", label: webT("settings.section.about") },
          ]}
        />
        {scoped === null ? <ChromiumSandboxCard /> : null}
      </div>

      {activeTab === "agent-approvals" ? (
        <div key="agent-approvals" id="agent-approvals" data-settings-tab-panel="agent-approvals" style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", minWidth: 0 }}>
          {scoped?.pending ? (
            <RemoteNote data="data-approvals-pending">{webT("settings.scope.loadingEnvironment")}</RemoteNote>
          ) : scoped !== null && scoped.machine === null ? (
            <RemoteNote data="data-approvals-remote-unavailable">{webT("settings.agentApprovals.machineUnavailable", { machine: scoped.label })}</RemoteNote>
          ) : (
            // This window's bots are not another machine's, whose permissions show the bot's id.
            <AgentApprovalsMain key={scoped?.machine?.nodeId ?? "local"} remoteMachineId={scoped?.machine?.nodeId ?? null} bots={scoped === null ? bots : undefined} onOpenInbox={onOpenInbox} />
          )}
        </div>
      ) : activeTab === "os-permissions" ? (
        <div key="os-permissions" id="os-permissions" data-settings-tab-panel="os-permissions" style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", minWidth: 0 }}>
          {remote ? (
            <RemoteNote data="data-os-permissions-remote">
              <span>{webT("settings.securitySystem.remoteOsPermissions", { machine: remote.label })}</span>
              {onOpenComputerUse ? <Button onClick={onOpenComputerUse}>{webT("settings.section.computerUse")}</Button> : null}
            </RemoteNote>
          ) : osPermissionsSupported ? (
            <PermissionsSettingsMain embedded {...(onOpenComputerUse ? { onOpenComputerUse } : {})} />
          ) : (
            <div
              style={{
                boxSizing: "border-box",
                marginInline: "auto",
                maxWidth: SETTINGS_SINGLE_COLUMN_MAX_WIDTH,
                padding: "24px 28px 48px",
                width: "100%",
              }}
            >
              <div data-os-permissions-unavailable="" style={CARD_STYLE}>
                <span style={text(13, MUTED)}>{webT("settings.securitySystem.osPermissionsUnavailable")}</span>
              </div>
            </div>
          )}
        </div>
      ) : activeTab === "developer" ? (
        <div key="developer" id="developer" data-settings-tab-panel="developer" style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", minWidth: 0 }}>
          {remote ? <RemoteNote data="data-this-app-note">{webT("settings.securitySystem.remoteThisApp", { machine: remote.label })}</RemoteNote> : null}
          <DeveloperSettingsMain embedded />
        </div>
      ) : activeTab === "about" ? (
        <div key="about" id="about" data-settings-tab-panel="about" style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", minWidth: 0 }}>
          {remote ? <RemoteNote data="data-this-app-note">{webT("settings.securitySystem.remoteThisApp", { machine: remote.label })}</RemoteNote> : null}
          <AboutSettingsMain />
        </div>
      ) : (
        <div key="secrets" id="secrets" data-settings-tab-panel="secrets" style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", minWidth: 0 }}>
          <ScopedSecrets scoped={scoped}><CertTrustSettingsCard /></ScopedSecrets>
        </div>
      )}
    </div>
  );
}
