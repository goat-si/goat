// Decommission a machine from the Fleet table (#4437): pick what happens, preview every stage from the machine itself
// (nothing changes), type the machine's device id to confirm, then follow its stage receipts live. Abort stops a
// running or waiting decommission (the machine stays drained).
import { useEffect, useId, useRef, useState } from "react";
import type {
  MachineDecommissionMode,
  MachineDecommissionOptions,
  MachineDecommissionRecord,
  MachineDecommissionStage,
  MachineDecommissionStageStatus,
  MachineDecommissionWipe,
} from "@goat2/contracts-rs";
import { XIcon } from "../components/solar/index.tsx";
import { HostErrorText } from "../i18n/HostErrorText";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { attachModalFocusTrap } from "../settings/memory/memoryPageHelpers.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import {
  defaultDecommissionOptions,
  isDecommissionActive,
  normalizeDecommissionOptions,
  type DecommissionAction,
} from "./fleetDecommissionClient.ts";

const STAGE_KEY: Record<MachineDecommissionStage, WebTranslationKey> = {
  drain: "fleet.decommission.stage.drain",
  wait_runs: "fleet.decommission.stage.waitRuns",
  uninstall_wipe: "fleet.decommission.stage.uninstallWipe",
  pen_leave: "fleet.decommission.stage.penLeave",
  fleet_forget: "fleet.decommission.stage.fleetForget",
  poweroff_hook: "fleet.decommission.stage.poweroffHook",
};

const STATUS_KEY: Record<MachineDecommissionStageStatus, WebTranslationKey> = {
  pending: "fleet.decommission.status.pending",
  running: "fleet.decommission.status.running",
  waiting: "fleet.decommission.status.waiting",
  done: "fleet.decommission.status.done",
  skipped: "fleet.decommission.status.skipped",
  failed: "fleet.decommission.status.failed",
};

const MODES: ReadonlyArray<readonly [MachineDecommissionMode, WebTranslationKey]> = [
  ["wait_for_active_runs", "fleet.decommission.mode.wait"],
  ["fail_if_busy", "fleet.decommission.mode.failIfBusy"],
  ["interrupt_and_stop", "fleet.decommission.mode.interrupt"],
];

const WIPES: ReadonlyArray<readonly [keyof MachineDecommissionWipe, WebTranslationKey]> = [
  ["worktrees", "fleet.decommission.wipe.worktrees"],
  ["caches", "fleet.decommission.wipe.caches"],
  ["providerAuth", "fleet.decommission.wipe.providerAuth"],
  ["goatData", "fleet.decommission.wipe.goatData"],
];

function wipePaths(record: MachineDecommissionRecord): string[] {
  const data = record.stages.find((s) => s.stage === "uninstall_wipe")?.data as { wipe?: Array<{ path?: unknown }> } | undefined;
  return (data?.wipe ?? []).map((w) => (typeof w.path === "string" ? w.path : "")).filter((p) => p.length > 0);
}

export interface FleetDecommissionDialogProps {
  readonly machineId: string;
  readonly machineLabel: string;
  /** The host's live record of this machine's decommission, when it has one. */
  readonly record: MachineDecommissionRecord | undefined;
  readonly onRequest: (options: MachineDecommissionOptions, action: DecommissionAction) => Promise<MachineDecommissionRecord>;
  readonly onClose: () => void;
}

export function FleetDecommissionDialog({ machineId, machineLabel, record, onRequest, onClose }: FleetDecommissionDialogProps) {
  const webT = useWebT();
  const titleId = useId();
  const dialogRef = useRef<HTMLDivElement>(null);
  const [options, setOptions] = useState<MachineDecommissionOptions>(() => record?.options ?? defaultDecommissionOptions());
  const [preview, setPreview] = useState<MachineDecommissionRecord | null>(null);
  const [confirm, setConfirm] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [started, setStarted] = useState<MachineDecommissionRecord | null>(null);
  // The host's record wins once it is newer than the answer this dialog got.
  const live = record !== undefined && !record.dryRun && (started === null || record.updatedAtMs >= started.updatedAtMs) ? record : started;
  const shown = live ?? preview;
  const locked = live !== null && live.state !== "aborted";

  // oxlint-disable-next-line goat/react-effect-budget -- traps focus in the open dialog and closes it on Escape
  useEffect(() => {
    const detach = dialogRef.current ? attachModalFocusTrap(dialogRef.current) : undefined;
    const onKey = (event: KeyboardEvent) => {
      if (isImeComposingEvent(event)) return;
      if (event.key === "Escape" && !busy) {
        event.preventDefault();
        onClose();
      }
    };
    document.addEventListener("keydown", onKey);
    return () => {
      detach?.();
      document.removeEventListener("keydown", onKey);
    };
  }, [busy, onClose]);

  const change = (next: MachineDecommissionOptions) => {
    setOptions(normalizeDecommissionOptions(next));
    setPreview(null);
  };

  const call = (action: DecommissionAction): Promise<void> => {
    setBusy(true);
    setError(null);
    return onRequest(options, action).then(
      (answer) => {
        if (action.kind === "preview") setPreview(answer);
        else setStarted(answer);
        setBusy(false);
      },
      (err: unknown) => {
        setError(err instanceof Error ? err.message : String(err));
        setBusy(false);
      },
    );
  };

  const canRun = preview !== null && confirm === machineId && !busy;
  const check = (label: WebTranslationKey, checked: boolean, onChange: (v: boolean) => void, disabled = false, id?: string) => (
    <label
      key={label}
      style={{
        alignItems: "center",
        display: "flex",
        gap: 8,
        fontSize: 13,
        lineHeight: 1.4,
        color: disabled ? "var(--fg-faint, var(--goat2-faint))" : "var(--fg-primary, var(--goat2-ink))",
        cursor: disabled || locked || busy ? "default" : "pointer",
      }}
    >
      <input
        type="checkbox"
        data-decommission-option={id ?? label}
        checked={checked}
        disabled={disabled || locked || busy}
        onChange={(e) => onChange(e.target.checked)}
        style={{ accentColor: "var(--fg-primary, var(--goat2-ink))", margin: 0 }}
      />
      {webT(label)}
    </label>
  );

  return (
    <div
      data-decommission-backdrop=""
      className="goat2-modal-backdrop"
      onClick={(event) => {
        if (event.target === event.currentTarget && !busy) onClose();
      }}
      style={{ zIndex: 1000 }}
    >
      <div
        ref={dialogRef}
        tabIndex={-1}
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        data-decommission-dialog={machineId}
        className="goat2-modal-dialog"
        style={{ maxWidth: 520 }}
      >
        <div className="goat2-modal-header">
          <div style={{ minWidth: 0, flex: 1 }}>
            <h2 id={titleId} className="goat2-modal-title">{webT("fleet.decommission.title", { name: machineLabel })}</h2>
            <p className="goat2-modal-description">{webT("fleet.decommission.intro", { name: machineLabel })}</p>
          </div>
          <button
            type="button"
            className="goat2-modal-close"
            disabled={busy}
            onClick={onClose}
            aria-label={webT(locked ? "fleet.decommission.close" : "fleet.decommission.cancel")}
          >
            <XIcon aria-hidden="true" style={{ width: 16, height: 16 }} />
          </button>
        </div>

        <div className="goat2-modal-body" style={{ display: "flex", flexDirection: "column", gap: 14 }}>
          <label style={{ display: "flex", flexDirection: "column", gap: 6 }}>
            <span style={{ fontSize: 12, fontWeight: 500, color: "var(--fg-muted, var(--goat2-muted))" }}>{webT("fleet.decommission.mode")}</span>
            <select
              data-decommission-mode=""
              className="goat2-modal-select"
              value={options.mode}
              disabled={locked || busy}
              onChange={(e) => change({ ...options, mode: e.target.value as MachineDecommissionMode })}
            >
              {MODES.map(([mode, key]) => (
                <option key={mode} value={mode}>{webT(key)}</option>
              ))}
            </select>
          </label>

          <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
            <span style={{ fontSize: 12, fontWeight: 500, color: "var(--fg-muted, var(--goat2-muted))" }}>{webT("fleet.decommission.wipeTitle")}</span>
            {WIPES.map(([key, label]) => check(label, options.wipe[key], (v) => change({ ...options, wipe: { ...options.wipe, [key]: v } }), false, `wipe.${key}`))}
          </div>
          <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
            {check("fleet.decommission.uninstall", options.uninstall, (v) => change({ ...options, uninstall: v }), options.wipe.goatData, "uninstall")}
            {check("fleet.decommission.leaveMesh", options.leaveMesh, (v) => change({ ...options, leaveMesh: v }), options.wipe.goatData, "leaveMesh")}
            {check("fleet.decommission.forget", options.forgetAcrossFleet, (v) => change({ ...options, forgetAcrossFleet: v }), false, "forget")}
            {check("fleet.decommission.powerOff", options.powerOff === "provider_hook", (v) => change({ ...options, powerOff: v ? "provider_hook" : "none" }), false, "powerOff")}
          </div>

          {shown !== null ? (
            <ol
              data-decommission-stages={shown.state}
              style={{
                backgroundColor: "var(--surface-code-well, var(--goat2-surface-subtle))",
                border: "1px solid var(--border-subtle, var(--goat2-border))",
                borderRadius: 10,
                display: "flex",
                flexDirection: "column",
                gap: 6,
                listStyle: "none",
                margin: 0,
                padding: "10px 12px",
              }}
            >
              {shown.stages.map((s) => (
                <li key={s.stage} data-decommission-stage={s.stage} data-status={s.status} style={{ display: "flex", flexDirection: "column", gap: 2 }}>
                  <span style={{ display: "flex", gap: 8, justifyContent: "space-between", fontSize: 13, fontWeight: 500, color: "var(--fg-primary, var(--goat2-ink))" }}>
                    <span>{webT(STAGE_KEY[s.stage])}</span>
                    <span style={{ fontSize: 12, color: s.status === "failed" ? "var(--signal-danger-text, var(--goat2-danger-text))" : "var(--fg-muted, var(--goat2-muted))" }}>{webT(STATUS_KEY[s.status])}</span>
                  </span>
                  {s.detail ? <span style={{ fontSize: 12, color: "var(--fg-muted, var(--goat2-muted))" }}>{s.detail}</span> : null}
                </li>
              ))}
            </ol>
          ) : (
            <div role="note" style={{ fontSize: 12, color: "var(--fg-faint, var(--goat2-faint))" }}>{webT("fleet.decommission.previewFirst")}</div>
          )}
          {preview !== null && live === null && wipePaths(preview).length > 0 ? (
            <div data-decommission-paths="" style={{ display: "flex", flexDirection: "column", gap: 4 }}>
              <span style={{ fontSize: 12, fontWeight: 500, color: "var(--fg-muted, var(--goat2-muted))" }}>{webT("fleet.decommission.pathsTitle")}</span>
              {wipePaths(preview).map((p) => (
                <code key={p} style={{ fontFamily: "var(--font-mono)", fontSize: 12, color: "var(--fg-primary, var(--goat2-ink))", wordBreak: "break-all" }}>{p}</code>
              ))}
            </div>
          ) : null}

          {preview !== null && !locked ? (
            <label style={{ display: "flex", flexDirection: "column", gap: 6 }}>
              <span style={{ fontSize: 12, fontWeight: 500, color: "var(--fg-muted, var(--goat2-muted))" }}>{webT("fleet.decommission.confirmLabel", { nodeId: machineId })}</span>
              <input
                data-decommission-confirm=""
                className="goat2-modal-input"
                value={confirm}
                disabled={busy}
                autoComplete="off"
                spellCheck={false}
                onChange={(e) => setConfirm(e.target.value)}
              />
            </label>
          ) : null}

          {error !== null ? (
            <div role="alert" style={{ fontSize: 12.5, color: "var(--signal-danger-text, var(--goat2-danger-text))" }}><HostErrorText message={error} /></div>
          ) : null}
        </div>

        <div className="goat2-modal-footer">
          <button type="button" className="goat2-modal-btn" onClick={onClose} disabled={busy}>
            {webT(locked ? "fleet.decommission.close" : "fleet.decommission.cancel")}
          </button>
          {live !== null && isDecommissionActive(live.state) ? (
            <button type="button" className="goat2-modal-btn" data-variant="danger" data-provider-action="decommission-abort" onClick={() => void call({ kind: "abort" })} disabled={busy}>
              {webT("fleet.decommission.abort")}
            </button>
          ) : null}
          {!locked ? (
            <>
              <button type="button" className="goat2-modal-btn" data-provider-action="decommission-preview" onClick={() => void call({ kind: "preview" })} disabled={busy}>
                {busy && preview === null ? webT("fleet.decommission.previewing") : webT("fleet.decommission.preview")}
              </button>
              <button type="button" className="goat2-modal-btn" data-variant="danger" data-provider-action="decommission-run" onClick={() => void call({ kind: "run", confirm })} disabled={!canRun}>
                {webT("fleet.decommission.start")}
              </button>
            </>
          ) : null}
        </div>
      </div>
    </div>
  );
}
