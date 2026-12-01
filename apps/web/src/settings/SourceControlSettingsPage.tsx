// Settings › Source Control: live Forge provider detection, host worktree origin toggle,
// and local Git / pull request workflow preferences.
import { useEffect, useState, useSyncExternalStore } from "react";
import type { ForgeProviderStatus, HostSettings } from "../host/wire.ts";
import { useClient } from "../host/HostProvider.tsx";
import { FAINT, INK, LINE, MUTED, Toggle, text } from "../providers/ui.tsx";
import { useWebT } from "../i18n/index.ts";
import { SETTINGS_SOURCE_CONTROL_PATH } from "./SettingsMode.tsx";
import {
  CARD_STYLE,
  CardHeader,
  MONO_TEXT,
  SECONDARY_BUTTON,
  SEGMENT_TRACK,
  SettingRow,
  StatusPill,
  disabledStyle,
  segmentButtonStyle,
  type PillTone,
} from "./projects/styles.tsx";

export { SETTINGS_SOURCE_CONTROL_PATH };

const WORKFLOW_PREFS_KEY = "goat2:sourceControl.prefs.v1";

export type DefaultPrMode = "ready" | "draft";

export interface SourceControlWorkflowPrefs {
  readonly defaultPrMode: DefaultPrMode;
  readonly autoLinkPr: boolean;
  readonly autoFetchBeforeBranch: boolean;
}

const DEFAULT_WORKFLOW_PREFS: SourceControlWorkflowPrefs = {
  defaultPrMode: "ready",
  autoLinkPr: true,
  autoFetchBeforeBranch: true,
};

function loadWorkflowPrefs(): SourceControlWorkflowPrefs {
  if (typeof localStorage === "undefined") return DEFAULT_WORKFLOW_PREFS;
  try {
    const raw = localStorage.getItem(WORKFLOW_PREFS_KEY);
    if (!raw) return DEFAULT_WORKFLOW_PREFS;
    const parsed: unknown = JSON.parse(raw);
    if (typeof parsed !== "object" || parsed === null) return DEFAULT_WORKFLOW_PREFS;
    const rec = parsed as Record<string, unknown>;
    return {
      defaultPrMode: rec.defaultPrMode === "draft" ? "draft" : "ready",
      autoLinkPr: typeof rec.autoLinkPr === "boolean" ? rec.autoLinkPr : true,
      autoFetchBeforeBranch:
        typeof rec.autoFetchBeforeBranch === "boolean" ? rec.autoFetchBeforeBranch : true,
    };
  } catch {
    return DEFAULT_WORKFLOW_PREFS;
  }
}

class SourceControlPrefsStore {
  private state: SourceControlWorkflowPrefs = loadWorkflowPrefs();
  private listeners = new Set<() => void>();

  get = (): SourceControlWorkflowPrefs => this.state;

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  update(patch: Partial<SourceControlWorkflowPrefs>): void {
    this.state = { ...this.state, ...patch };
    try {
      if (typeof localStorage !== "undefined") {
        localStorage.setItem(WORKFLOW_PREFS_KEY, JSON.stringify(this.state));
      }
    } catch {
      // Keep in-memory state when storage is unavailable.
    }
    for (const listener of this.listeners) listener();
  }
}

const workflowPrefsStore = new SourceControlPrefsStore();

function providerPill(provider: ForgeProviderStatus): { readonly tone: PillTone; readonly key: "authenticated" | "signedOut" | "missing" | "unknown" } {
  if (provider.status === "missing") return { tone: "muted", key: "missing" };
  if (provider.auth.status === "authenticated") return { tone: "ready", key: "authenticated" };
  if (provider.auth.status === "unauthenticated") return { tone: "warn", key: "signedOut" };
  return { tone: "muted", key: "unknown" };
}

export function SourceControlSettingsMain() {
  const webT = useWebT();
  const client = useClient();
  const workflowPrefs = useSyncExternalStore(
    workflowPrefsStore.subscribe,
    workflowPrefsStore.get,
    workflowPrefsStore.get,
  );

  const [providers, setProviders] = useState<ReadonlyArray<ForgeProviderStatus>>([]);
  const [forgeLoading, setForgeLoading] = useState(true);
  const [forgeError, setForgeError] = useState<string | null>(null);

  const [hostSettings, setHostSettings] = useState<HostSettings | null>(null);
  const [savingOrigin, setSavingOrigin] = useState(false);
  const [originError, setOriginError] = useState<string | null>(null);

  const fetchProviders = () => {
    setForgeLoading(true);
    setForgeError(null);
    void client
      .forgeProviders()
      .then((res) => {
        setForgeLoading(false);
        if (res.ok) {
          setProviders(res.value?.forgeProviders ?? []);
          return;
        }
        setForgeError(res.error?.message ?? webT("app.hostRefused"));
      })
      .catch(() => {
        setForgeLoading(false);
        setForgeError(webT("app.hostRefused"));
      });
  };

  // oxlint-disable-next-line goat/react-effect-budget -- subscribe to live HostSettings and load forge provider discovery from HostClient on mount
  useEffect(() => {
    const stopSettings = client.watchSettings(setHostSettings);
    let active = true;
    setForgeLoading(true);
    setForgeError(null);
    void client
      .forgeProviders()
      .then((res) => {
        if (!active) return;
        setForgeLoading(false);
        if (res.ok) {
          setProviders(res.value?.forgeProviders ?? []);
          return;
        }
        setForgeError(res.error?.message ?? webT("app.hostRefused"));
      })
      .catch(() => {
        if (!active) return;
        setForgeLoading(false);
        setForgeError(webT("app.hostRefused"));
      });
    return () => {
      active = false;
      stopSettings();
    };
  }, [client]);

  const startFromOrigin = hostSettings?.newWorktreesStartFromOrigin ?? true;
  const hostLive = hostSettings !== null;

  const handleToggleStartFromOrigin = (next: boolean) => {
    if (!hostLive || savingOrigin) return;
    setSavingOrigin(true);
    setOriginError(null);
    void client
      .updateSettings({ newWorktreesStartFromOrigin: next })
      .then((res) => {
        setSavingOrigin(false);
        if (res.ok) {
          setHostSettings((prev) => (prev ? { ...prev, newWorktreesStartFromOrigin: next } : prev));
          return;
        }
        setOriginError(res.error?.message ?? webT("app.hostRefused"));
      })
      .catch(() => {
        setSavingOrigin(false);
        setOriginError(webT("app.hostRefused"));
      });
  };

  const pillLabel = (key: "authenticated" | "signedOut" | "missing" | "unknown") => {
    if (key === "authenticated") return webT("settings.sourceControl.statusAuthenticated");
    if (key === "signedOut") return webT("settings.sourceControl.statusSignedOut");
    if (key === "missing") return webT("settings.sourceControl.statusMissing");
    return webT("settings.sourceControl.statusUnknown");
  };

  return (
    <div
      data-settings-page="source-control"
      style={{
        backgroundColor: "var(--goat2-canvas, #FFFFFF)",
        display: "flex",
        flex: "1 1 0%",
        justifyContent: "center",
        minWidth: 0,
        overflow: "auto",
      }}
    >
      <div
        style={{
          boxSizing: "border-box",
          display: "flex",
          flexDirection: "column",
          gap: 18,
          maxWidth: 1180,
          padding: "28px 36px 48px",
          width: "100%",
        }}
      >
        <header style={{ display: "flex", flexDirection: "column", gap: 4 }}>
          <h1 style={{ ...text(20, INK, 600), margin: 0 }}>{webT("settings.sourceControl.title")}</h1>
          <p style={{ ...text(13, MUTED), margin: 0 }}>{webT("settings.sourceControl.subtitle")}</p>
        </header>

        {/* Forge Providers */}
        <section aria-label={webT("settings.sourceControl.forgeTitle")} data-forge-providers-card="" style={CARD_STYLE}>
          <CardHeader
            title={webT("settings.sourceControl.forgeTitle")}
            description={webT("settings.sourceControl.forgeSubtitle")}
            action={
              <button
                type="button"
                disabled={forgeLoading}
                onClick={fetchProviders}
                style={{ ...SECONDARY_BUTTON, ...disabledStyle(forgeLoading) }}
              >
                {forgeLoading
                  ? webT("settings.sourceControl.refreshing")
                  : webT("settings.sourceControl.refresh")}
              </button>
            }
          />

          {forgeError ? (
            <div role="alert" style={text(12, "var(--goat2-danger, #D83A3A)")}>
              {forgeError}
            </div>
          ) : null}

          {forgeLoading && providers.length === 0 ? (
            <div role="status" style={text(12, MUTED)}>
              {webT("settings.sourceControl.loading")}
            </div>
          ) : providers.length === 0 ? (
            <div style={text(12, MUTED)}>{webT("settings.sourceControl.empty")}</div>
          ) : (
            <div style={{ display: "flex", flexDirection: "column" }}>
              {providers.map((provider, index) => {
                const badge = providerPill(provider);
                return (
                  <div
                    key={provider.kind}
                    data-forge-provider={provider.kind}
                    style={{
                      borderTop: index === 0 ? `1px solid ${LINE}` : `1px solid ${LINE}`,
                      display: "flex",
                      flexDirection: "column",
                      gap: 6,
                      paddingBlock: 12,
                    }}
                  >
                    <div
                      style={{
                        alignItems: "center",
                        display: "flex",
                        flexWrap: "wrap",
                        gap: 10,
                        justifyContent: "space-between",
                      }}
                    >
                      <div style={{ alignItems: "center", display: "flex", gap: 8 }}>
                        <span style={text(13, INK, 600)}>{provider.label}</span>
                        {provider.executable ? (
                          <code style={{ ...text(11, MUTED), ...MONO_TEXT }}>{provider.executable}</code>
                        ) : null}
                      </div>
                      <StatusPill label={pillLabel(badge.key)} tone={badge.tone} dot />
                    </div>
                    <div
                      style={{
                        display: "flex",
                        flexWrap: "wrap",
                        gap: 16,
                        fontVariantNumeric: "tabular-nums",
                      }}
                    >
                      {provider.auth.account ? (
                        <span style={text(12, MUTED)}>
                          {webT("settings.sourceControl.accountLabel")}:{" "}
                          <strong style={{ color: INK, fontWeight: 500 }}>{provider.auth.account}</strong>
                        </span>
                      ) : null}
                      {provider.auth.host ? (
                        <span style={text(12, MUTED)}>
                          {webT("settings.sourceControl.hostLabel")}:{" "}
                          <strong style={{ color: INK, fontWeight: 500 }}>{provider.auth.host}</strong>
                        </span>
                      ) : null}
                      {provider.version ? (
                        <span style={text(12, MUTED)}>
                          {webT("settings.sourceControl.versionLabel")}:{" "}
                          <strong style={{ color: INK, fontWeight: 500 }}>{provider.version}</strong>
                        </span>
                      ) : null}
                    </div>
                    {provider.detail ? <div style={text(12, MUTED)}>{provider.detail}</div> : null}
                    {provider.status === "missing" && provider.installHint ? (
                      <div style={text(12, FAINT)}>
                        {webT("settings.sourceControl.installHintLabel")}:{" "}
                        <code style={{ ...MONO_TEXT, color: MUTED }}>{provider.installHint}</code>
                      </div>
                    ) : null}
                  </div>
                );
              })}
            </div>
          )}
        </section>

        {/* Host Worktree Defaults */}
        <section aria-label={webT("settings.sourceControl.worktreesTitle")} style={CARD_STYLE}>
          <CardHeader
            title={webT("settings.sourceControl.worktreesTitle")}
            description={webT("settings.sourceControl.worktreesSubtitle")}
          />
          <SettingRow
            label={webT("settings.sourceControl.startFromOriginTitle")}
            description={webT("settings.sourceControl.startFromOriginLine")}
            first
          >
            {savingOrigin ? (
              <span style={text(12, FAINT)}>{webT("settings.sourceControl.saving")}</span>
            ) : null}
            <Toggle
              label={webT("settings.sourceControl.startFromOriginTitle")}
              on={startFromOrigin}
              disabled={!hostLive || savingOrigin}
              onChange={handleToggleStartFromOrigin}
            />
          </SettingRow>
          {!hostLive ? (
            <div style={text(12, FAINT)}>{webT("settings.sourceControl.hostOffline")}</div>
          ) : null}
          {originError ? (
            <div role="alert" style={text(12, "var(--goat2-danger, #D83A3A)")}>
              {originError}
            </div>
          ) : null}
        </section>

        {/* PR & Git Workflow Preferences */}
        <section aria-label={webT("settings.sourceControl.workflowTitle")} style={CARD_STYLE}>
          <CardHeader
            title={webT("settings.sourceControl.workflowTitle")}
            description={webT("settings.sourceControl.workflowSubtitle")}
          />

          <SettingRow
            label={webT("settings.sourceControl.defaultPrModeTitle")}
            description={webT("settings.sourceControl.defaultPrModeLine")}
            first
          >
            <div role="group" aria-label={webT("settings.sourceControl.defaultPrModeTitle")} style={SEGMENT_TRACK}>
              <button
                type="button"
                aria-pressed={workflowPrefs.defaultPrMode === "ready"}
                onClick={() => workflowPrefsStore.update({ defaultPrMode: "ready" })}
                style={segmentButtonStyle(workflowPrefs.defaultPrMode === "ready")}
              >
                {webT("settings.sourceControl.prModeReady")}
              </button>
              <button
                type="button"
                aria-pressed={workflowPrefs.defaultPrMode === "draft"}
                onClick={() => workflowPrefsStore.update({ defaultPrMode: "draft" })}
                style={segmentButtonStyle(workflowPrefs.defaultPrMode === "draft")}
              >
                {webT("settings.sourceControl.prModeDraft")}
              </button>
            </div>
          </SettingRow>

          <SettingRow
            label={webT("settings.sourceControl.autoLinkPrTitle")}
            description={webT("settings.sourceControl.autoLinkPrLine")}
          >
            <Toggle
              label={webT("settings.sourceControl.autoLinkPrTitle")}
              on={workflowPrefs.autoLinkPr}
              onChange={(next) => workflowPrefsStore.update({ autoLinkPr: next })}
            />
          </SettingRow>

          <SettingRow
            label={webT("settings.sourceControl.autoFetchTitle")}
            description={webT("settings.sourceControl.autoFetchLine")}
          >
            <Toggle
              label={webT("settings.sourceControl.autoFetchTitle")}
              on={workflowPrefs.autoFetchBeforeBranch}
              onChange={(next) => workflowPrefsStore.update({ autoFetchBeforeBranch: next })}
            />
          </SettingRow>
        </section>
      </div>
    </div>
  );
}
