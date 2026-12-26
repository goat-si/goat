// Settings › General (#global-instructions): plain-language Global Instructions editor backed by
// exact MEMORY.md (`memory_read_file` / `memory_write_file` with `baseRevision` and `allowShrink: true`).
// Surfaces the 2,500-character L1 injection budget (`MEMORY_RULES_L1_MAX_CHARS`), rule precedence,
// and isolated-thread scope without adding a 14th Settings page.
import { useId, useState, useSyncExternalStore } from "react";
import type { MachineRef } from "@goat2/contracts-rs";
import { V1SettingsButton, V1SettingsSection } from "../../surfaces.settings.ts";
import type { HostClient } from "../../host/client.ts";
import {
  MEMORY_RULES_L1_MAX_CHARS,
  memoryReadFile,
  memoryWriteFile,
} from "../../host/memory.ts";
import { useOptionalHostClient, useHostSelector } from "../../host/HostProvider.tsx";
import { useHostCapability } from "../../host/hostCapabilityHook.ts";
import { useWebLocale, useWebT } from "../../i18n/index.ts";
import { HostErrorText } from "../../i18n/HostErrorText.tsx";
import { keptPlace, useKeptEdit } from "../../ui-state/keptText.ts";
import type { SettingsPagePath } from "../settingsSearch.ts";
import { useSettingsMachineScope } from "../settingsScope.tsx";

export const GLOBAL_INSTRUCTIONS_L1_BUDGET = MEMORY_RULES_L1_MAX_CHARS;
const MEMORY_RULES_PATH = "MEMORY.md";

interface MemoryRulesState {
  readonly status: "idle" | "loading" | "ready" | "unavailable" | "error";
  readonly savedContent: string;
  readonly revision: string | null;
  readonly error: string | null;
}

const INITIAL_STATE: MemoryRulesState = {
  status: "idle",
  savedContent: "",
  revision: null,
  error: null,
};

interface ClientRulesStore {
  state: MemoryRulesState;
  inFlight: boolean;
  stopClientWatch: (() => void) | null;
  readonly listeners: Set<() => void>;
  readonly subscribe: (cb: () => void) => () => void;
  readonly reload: () => void;
  readonly applySaved: (content: string, revision: string) => void;
}

const clientStores = new WeakMap<HostClient, Map<string, ClientRulesStore>>();

function scopedMemoryClient(client: HostClient, machine: MachineRef | null): HostClient {
  if (!machine) return client;
  return {
    command: (body, clientRequestId, options) =>
      client.command({ ...body, machine } as never, clientRequestId, options),
  } as HostClient;
}

function getRulesStore(client: HostClient, machine: MachineRef | null): ClientRulesStore {
  const scopeKey = machine ? machine.nodeId : "local";
  let byScope = clientStores.get(client);
  if (!byScope) {
    byScope = new Map();
    clientStores.set(client, byScope);
  }
  const existing = byScope.get(scopeKey);
  if (existing) return existing;

  const targetClient = scopedMemoryClient(client, machine);
  const store: ClientRulesStore = {
    state: INITIAL_STATE,
    inFlight: false,
    stopClientWatch: null,
    listeners: new Set(),
    subscribe(cb) {
      store.listeners.add(cb);
      if (store.stopClientWatch === null) {
        store.stopClientWatch = client.subscribe(() => {
          if (
            client.getSnapshot().connection === "open" &&
            (store.state.status === "idle" || store.state.status === "unavailable") &&
            !store.inFlight
          ) {
            store.reload();
          }
        });
      }
      if (
        client.getSnapshot().connection === "open" &&
        store.state.status === "idle" &&
        !store.inFlight
      ) {
        store.reload();
      }
      return () => {
        store.listeners.delete(cb);
        if (store.listeners.size === 0 && store.stopClientWatch !== null) {
          const stop = store.stopClientWatch;
          store.stopClientWatch = null;
          stop();
        }
      };
    },
    reload() {
      if (store.inFlight) return;
      store.inFlight = true;
      store.state = { ...store.state, status: "loading", error: null };
      for (const l of [...store.listeners]) l();
      void memoryReadFile(targetClient, { path: MEMORY_RULES_PATH }).then((res) => {
        store.inFlight = false;
        if (res.ok) {
          store.state = {
            status: "ready",
            savedContent: res.value.content,
            revision: res.value.revision ?? null,
            error: null,
          };
        } else if (res.kind === "not_found") {
          store.state = {
            status: "ready",
            savedContent: "",
            revision: null,
            error: null,
          };
        } else if (res.kind === "unavailable") {
          store.state = {
            status: "unavailable",
            savedContent: "",
            revision: null,
            error: res.message,
          };
        } else {
          store.state = {
            status: "error",
            savedContent: store.state.savedContent,
            revision: store.state.revision,
            error: res.message,
          };
        }
        for (const l of [...store.listeners]) l();
      });
    },
    applySaved(content, revision) {
      store.state = {
        status: "ready",
        savedContent: content,
        revision,
        error: null,
      };
      for (const l of [...store.listeners]) l();
    },
  };
  byScope.set(scopeKey, store);
  return store;
}

const noopSubscribe = () => () => {};
const UNAVAILABLE_STATE: MemoryRulesState = {
  status: "unavailable",
  savedContent: "",
  revision: null,
  error: null,
};
const readUnavailable = (): MemoryRulesState => UNAVAILABLE_STATE;

export interface GlobalInstructionsCardProps {
  readonly onOpenSettings?: ((path: SettingsPagePath, hash?: string) => void) | undefined;
}

export function GlobalInstructionsCard({ onOpenSettings }: GlobalInstructionsCardProps = {}) {
  const scopeCtx = useSettingsMachineScope();
  const client = useOptionalHostClient();
  const remoteMemory = useHostCapability(client, "remoteMemory");
  const scope = scopeCtx?.scope;
  const isNonLocalScope =
    scope !== undefined &&
    (scope.kind !== "environment" || !scope.isLocal);
  const remoteMachine =
    scope?.kind === "environment" && !scope.isLocal && scope.online && remoteMemory === true
      ? scope.remoteMachine
      : null;
  const blockedNonLocal = isNonLocalScope && remoteMachine === null;
  const scopeKey = blockedNonLocal ? "blocked" : (remoteMachine?.nodeId ?? "local");
  return (
    <GlobalInstructionsCardBody
      key={scopeKey}
      onOpenSettings={onOpenSettings}
      remoteMachine={remoteMachine}
      blockedNonLocal={blockedNonLocal}
    />
  );
}

function GlobalInstructionsCardBody({
  onOpenSettings,
  remoteMachine,
  blockedNonLocal,
}: GlobalInstructionsCardProps & {
  readonly remoteMachine: MachineRef | null;
  readonly blockedNonLocal: boolean;
}) {
  const tr = useWebT();
  const locale = useWebLocale();
  const textareaId = useId();
  const client = useOptionalHostClient();
  const online = useHostSelector((s) => s.connection === "open", Object.is);
  const store = client && !blockedNonLocal ? getRulesStore(client, remoteMachine) : null;
  const loaded = useSyncExternalStore(
    store ? store.subscribe : noopSubscribe,
    store ? () => store.state : readUnavailable,
    store ? () => store.state : readUnavailable,
  );

  // A read that failed after a good one still shows what that one read.
  const read = loaded.status === "ready" || (loaded.status === "error" && loaded.revision !== null);
  const edit = useKeptEdit(keptPlace("global-instructions", remoteMachine?.nodeId), read ? loaded.savedContent : null);
  const [saving, setSaving] = useState(false);
  const [savedNotice, setSavedNotice] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [focused, setFocused] = useState(false);

  const value = edit.text;
  const dirty = edit.edited;
  const charCount = [...value].length;
  const overBudget = charCount > GLOBAL_INSTRUCTIONS_L1_BUDGET;
  const editable = online && loaded.status === "ready" && !saving && !blockedNonLocal;

  const handleSave = async () => {
    if (!client || !store || !dirty || !editable) return;
    setSaving(true);
    setSaveError(null);
    setSavedNotice(false);
    const outcome = await memoryWriteFile(scopedMemoryClient(client, remoteMachine), {
      path: MEMORY_RULES_PATH,
      content: value,
      ...(loaded.revision ? { baseRevision: loaded.revision } : {}),
      allowShrink: true,
    });
    setSaving(false);
    if (!outcome.ok) {
      setSaveError(outcome.message);
      return;
    }
    if (outcome.value.status === "ok") {
      store.applySaved(value, outcome.value.edit.revision ?? loaded.revision ?? "");
      edit.saved(value);
      setSavedNotice(true);
      return;
    }
    if (outcome.value.status === "conflict") {
      store.applySaved(outcome.value.currentContent, outcome.value.currentRevision);
      setSaveError(tr("help.globalInstructions.conflictError"));
      return;
    }
    setSaveError(tr("help.globalInstructions.saveFailed"));
  };

  return (
    <V1SettingsSection id="global-instructions" title={tr("help.globalInstructions.title")}>
      <div
        data-global-instructions-card=""
        style={{
          display: "flex",
          flexDirection: "column",
          gap: 10,
          padding: "14px 16px",
        }}
      >
        <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
          <p style={{ margin: 0, fontSize: 13, lineHeight: "19px", color: "var(--fg-secondary)" }}>
            {tr("help.globalInstructions.description")}
          </p>
          <p style={{ margin: 0, fontSize: 12, lineHeight: "17px", color: "var(--fg-muted)" }}>
            {tr("help.globalInstructions.precedenceNote")}
          </p>
        </div>

        {!online ? (
          <div
            role="status"
            data-global-instructions-offline=""
            style={{
              backgroundColor: "var(--surface-code-well)",
              borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
              padding: "8px 12px",
              fontSize: 12.5,
              color: "var(--fg-muted)",
            }}
          >
            {tr("help.globalInstructions.offline")}
          </div>
        ) : loaded.status === "loading" ? (
          <div
            aria-busy="true"
            data-global-instructions-loading=""
            style={{ fontSize: 13, color: "var(--fg-muted)", paddingBlock: 12 }}
          >
            {tr("help.globalInstructions.loading")}
          </div>
        ) : loaded.status === "unavailable" ? (
          <div
            role="status"
            data-global-instructions-unavailable=""
            style={{
              backgroundColor: "var(--surface-code-well)",
              borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
              padding: "8px 12px",
              fontSize: 12.5,
              color: "var(--fg-muted)",
            }}
          >
            {tr("help.globalInstructions.unavailable")}
          </div>
        ) : (
          <>
            <div style={{ display: "flex", alignItems: "baseline", justifyContent: "space-between", gap: 8 }}>
              <label
                htmlFor={textareaId}
                style={{ fontSize: 12, fontWeight: 500, color: "var(--fg-muted)" }}
              >
                {tr("help.globalInstructions.fieldLabel")}
              </label>
              <span
                data-global-instructions-count=""
                style={{
                  fontSize: 12,
                  fontVariantNumeric: "tabular-nums",
                  color: overBudget ? "var(--signal-danger-text)" : "var(--fg-muted)",
                }}
              >
                {tr("help.globalInstructions.budgetCount", {
                  count: charCount.toLocaleString(locale),
                  limit: GLOBAL_INSTRUCTIONS_L1_BUDGET.toLocaleString(locale),
                })}
              </span>
            </div>

            <textarea
              id={textareaId}
              data-global-instructions-input=""
              rows={7}
              value={value}
              readOnly={!editable}
              placeholder={tr("help.globalInstructions.placeholder")}
              onFocus={() => setFocused(true)}
              onBlur={() => setFocused(false)}
              onChange={(e) => {
                edit.write(e.target.value);
                setSavedNotice(false);
                setSaveError(null);
              }}
              style={{
                width: "100%",
                boxSizing: "border-box",
                resize: "vertical",
                minHeight: 128,
                padding: "10px 12px",
                borderRadius: "var(--radius-control)",
                border: `1px solid ${focused ? "var(--fg-muted)" : "var(--border-bevel-inner)"}`,
                boxShadow: focused ? "0 0 0 1px var(--fg-muted)" : "none",
                outline: "none",
                backgroundColor: "var(--surface-bevel-inner)",
                color: "var(--fg-primary)",
                fontSize: 13,
                lineHeight: "19px",
                fontFamily: "var(--font-sans)",
              }}
            />

            {overBudget ? (
              <p
                role="status"
                data-global-instructions-over-budget=""
                style={{ margin: 0, fontSize: 12, color: "var(--signal-danger-text)" }}
              >
                {tr("help.globalInstructions.overBudgetWarning", {
                  limit: GLOBAL_INSTRUCTIONS_L1_BUDGET.toLocaleString(locale),
                })}
              </p>
            ) : null}

            <p style={{ margin: 0, fontSize: 12, lineHeight: "17px", color: "var(--fg-muted)" }}>
              {tr("help.globalInstructions.isolatedNote")}
            </p>

            {edit.newer && !saving && !saveError ? (
              <p role="status" data-kept-text-changed="" style={{ margin: 0, fontSize: 12.5, color: "var(--fg-muted)" }}>
                {tr("common.keptTextChanged")}
              </p>
            ) : null}
            {loaded.error ? (
              <p role="alert" style={{ margin: 0, fontSize: 12.5, color: "var(--signal-danger-text)" }}>
                {loaded.error}
              </p>
            ) : null}
            {saveError ? (
              <p
                role="alert"
                data-global-instructions-error=""
                style={{ margin: 0, fontSize: 12.5, color: "var(--signal-danger-text)" }}
              >
                <HostErrorText message={saveError} />
              </p>
            ) : null}
            {savedNotice && !dirty ? (
              <p
                role="status"
                data-global-instructions-saved=""
                style={{ margin: 0, fontSize: 12.5, color: "var(--fg-muted)" }}
              >
                {tr("help.globalInstructions.saved")}
              </p>
            ) : null}

            <div
              style={{
                display: "flex",
                alignItems: "center",
                justifyContent: "space-between",
                gap: 8,
                flexWrap: "wrap",
                paddingTop: 4,
              }}
            >
              <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                {onOpenSettings ? (
                  <V1SettingsButton
                    variant="outline"
                    size="sm"
                    onClick={() => onOpenSettings("/settings/memory-storage")}
                  >
                    {tr("help.globalInstructions.openMemory")}
                  </V1SettingsButton>
                ) : null}
                {loaded.status === "error" && store ? (
                  <V1SettingsButton variant="outline" size="sm" onClick={() => store.reload()}>
                    {tr("help.globalInstructions.reload")}
                  </V1SettingsButton>
                ) : null}
              </div>

              <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                <V1SettingsButton
                  variant="outline"
                  size="sm"
                  disabled={!dirty || saving}
                  onClick={() => {
                    edit.drop();
                    setSaveError(null);
                    setSavedNotice(false);
                  }}
                >
                  {tr(edit.newer ? "common.keptTextUseNew" : "help.globalInstructions.discard")}
                </V1SettingsButton>
                <button
                  type="button"
                  data-global-instructions-save=""
                  disabled={!dirty || !editable}
                  onClick={() => void handleSave()}
                  style={{
                    height: 30,
                    paddingInline: 14,
                    borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
                    border: "1px solid var(--fg-primary)",
                    backgroundColor: "var(--fg-primary)",
                    color: "var(--fg-on-primary)",
                    fontSize: 13,
                    fontWeight: 500,
                    cursor: !dirty || !editable ? "default" : "pointer",
                    opacity: !dirty || !editable ? 0.45 : 1,
                  }}
                >
                  {saving ? tr("help.globalInstructions.saving") : tr(edit.newer ? "common.keptTextReplace" : "help.globalInstructions.save")}
                </button>
              </div>
            </div>
          </>
        )}
      </div>
    </V1SettingsSection>
  );
}
