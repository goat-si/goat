// Settings › Security & System (System group): strict 720px single-column surface uniting
// #secrets, #os-permissions (consolidated macOS/Windows/Linux permissions), #developer, and #about.
import { useState, type ReactNode } from "react";
import type { MachineRef } from "@goat2/contracts-rs";
import { ScopedClientProvider, useOptionalHostClient } from "../host/HostProvider.tsx";
import { useHostCapability } from "../host/hostCapabilityHook.ts";
import { machineScopedClient } from "../host/machineScopedClient.ts";
import { SettingsScopeSentence, useSettingsMachineScope } from "./settingsScope.tsx";
import { useWebT } from "../i18n/index.ts";
import { Button, MUTED, text } from "../providers/ui.tsx";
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

/** The scoped machine when it is another one; `openable` when this home host can open its secrets now. */
function useRemoteScope(): { readonly machine: MachineRef | null; readonly label: string; readonly openable: boolean; readonly pending: boolean } | null {
  const scopeCtx = useSettingsMachineScope();
  const client = useOptionalHostClient();
  const capable = useHostCapability(client, "remoteSecrets") === true;
  // Until this host says whether it scopes Settings to machines, the default may still turn out to be another one.
  const scoping = useHostCapability(client, "remoteSettings");
  const scopingUnknown = client !== null && scoping === null;
  const scope = scopeCtx?.scope;
  // While the chosen machine resolves, nothing runs on this machine in its place; one that can't resolve shows a notice.
  if (scope?.kind === "loading") return { machine: null, label: scope.label, openable: false, pending: true };
  if (scope?.kind === "unavailable") return { machine: null, label: scope.label, openable: false, pending: false };
  if (scopeCtx && scopingUnknown && scope?.kind === "environment" && scope.isLocal) {
    return { machine: null, label: scope.label, openable: false, pending: true };
  }
  if (scope?.kind !== "environment" || scope.isLocal || !scope.remoteMachine) return null;
  const machine = scope.remoteMachine;
  return { machine, label: machine.name.trim() || machine.nodeId, openable: capable && scope.online, pending: false };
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
        <SecretsSettingsMain />
      </ForgetSecretValueOnFailure.Provider>
    </ScopedClientProvider>
  );
}

/** Dedicated Vault & Secrets page (/settings/secrets) with full remote-machine vault parity. */
export function VaultSecretsPage() {
  const webT = useWebT();
  const scoped = useRemoteScope();
  const remote = scoped?.pending ? null : scoped;
  return (
    <div
      data-settings-page="secrets"
      style={{
        backgroundColor: "var(--surface-well, var(--goat2-canvas, #FFFFFF))",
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
        {scoped?.pending ? null : !remote ? (
          <SecretsSettingsMain />
        ) : remote.openable && remote.machine ? (
          <RemoteSecrets key={remote.machine.nodeId} machine={remote.machine} label={remote.label} />
        ) : (
          <RemoteNote data="data-secrets-remote-unavailable">{webT("settings.securitySystem.remoteUnavailable", { machine: remote.label })}</RemoteNote>
        )}
      </div>
    </div>
  );
}

export interface SecuritySystemSettingsMainProps {
  readonly tab?: SecuritySystemTab | undefined;
  readonly onSelectTab?: ((tab: SecuritySystemTab) => void) | undefined;
  readonly onOpenComputerUse?: (() => void) | undefined;
}

export function SecuritySystemSettingsMain({
  tab,
  onSelectTab,
  onOpenComputerUse,
}: SecuritySystemSettingsMainProps = {}) {
  const webT = useWebT();
  const [localTab, setLocalTab] = useState<SecuritySystemTab>(tab ?? "secrets");
  const activeTab: SecuritySystemTab = tab ?? localTab;
  const osPermissionsSupported = permissionsAvailable();
  // Another machine: its secrets run there; its OS permissions show in Computer use; Developer and About stay this app's.
  const scoped = useRemoteScope();
  // A pending scope keeps the Secrets tab empty; the other tabs read as this machine's until it resolves.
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
        backgroundColor: "var(--surface-well, var(--goat2-canvas, #FFFFFF))",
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
            { id: "os-permissions", label: webT("settings.securitySystem.osPermissionsTitle") },
            { id: "developer", label: webT("settings.section.developer") },
            { id: "about", label: webT("settings.section.about") },
          ]}
        />
        {scoped === null ? <ChromiumSandboxCard /> : null}
      </div>

      {activeTab === "os-permissions" ? (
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
          {scoped?.pending ? null : !remote ? (
            <>
              <SecretsSettingsMain />
              <CertTrustSettingsCard />
            </>
          ) : remote.openable && remote.machine ? (
            <RemoteSecrets key={remote.machine.nodeId} machine={remote.machine} label={remote.label} />
          ) : (
            <RemoteNote data="data-secrets-remote-unavailable">{webT("settings.securitySystem.remoteUnavailable", { machine: remote.label })}</RemoteNote>
          )}
        </div>
      )}
    </div>
  );
}
