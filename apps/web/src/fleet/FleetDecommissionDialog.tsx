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
import { HostErrorText } from "../i18n/HostErrorText";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { Button, INK, MUTED, FAINT, text } from "../providers/ui.tsx";
import { attachModalFocusTrap } from "../settings/memory/memoryPageHelpers.ts";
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
      if (event.key === "Escape" && !busy) onClose();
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
    <label key={label} style={{ alignItems: "center", display: "flex", gap: 8, ...text(13, disabled ? FAINT : INK) }}>
      <input type="checkbox" data-decommission-option={id ?? label} checked={checked} disabled={disabled || locked || busy} onChange={(e) => onChange(e.target.checked)} />
      {webT(label)}
    </label>
  );

  return (
    <div
      data-decommission-backdrop=""
      onClick={(event) => {
        if (event.target === event.currentTarget && !busy) onClose();
      }}
      style={{ alignItems: "center", backgroundColor: "var(--goat2-scrim, rgba(0, 0, 0, 0.35))", display: "flex", inset: 0, justifyContent: "center", padding: 20, position: "fixed", zIndex: 1000 }}
    >
      <div
        ref={dialogRef}
        tabIndex={-1}
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        data-decommission-dialog={machineId}
        style={{
          backgroundColor: "var(--goat2-surface, #FFFFFF)",
          border: "1px solid var(--goat2-border, #ECECEC)",
          borderRadius: 12,
          boxShadow: "var(--goat2-shadow-popover, 0 12px 32px rgba(0, 0, 0, 0.14))",
          boxSizing: "border-box",
          display: "flex",
          flexDirection: "column",
          gap: 12,
          maxHeight: "calc(100vh - 40px)",
          maxWidth: 520,
          overflowY: "auto",
          padding: "20px 22px",
          width: "100%",
        }}
      >
        <h2 id={titleId} style={{ ...text(15, INK, 600), margin: 0 }}>{webT("fleet.decommission.title", { name: machineLabel })}</h2>
        <div style={text(13, MUTED)}>{webT("fleet.decommission.intro", { name: machineLabel })}</div>

        <label style={{ display: "flex", flexDirection: "column", gap: 6 }}>
          <span style={text(12, MUTED, 500)}>{webT("fleet.decommission.mode")}</span>
          <select
            data-decommission-mode=""
            value={options.mode}
            disabled={locked || busy}
            onChange={(e) => change({ ...options, mode: e.target.value as MachineDecommissionMode })}
            style={{ borderRadius: 8, height: 30, paddingInline: 8, ...text(13, INK) }}
          >
            {MODES.map(([mode, key]) => (
              <option key={mode} value={mode}>{webT(key)}</option>
            ))}
          </select>
        </label>

        <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
          <span style={text(12, MUTED, 500)}>{webT("fleet.decommission.wipeTitle")}</span>
          {WIPES.map(([key, label]) => check(label, options.wipe[key], (v) => change({ ...options, wipe: { ...options.wipe, [key]: v } }), false, `wipe.${key}`))}
        </div>
        <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
          {check("fleet.decommission.uninstall", options.uninstall, (v) => change({ ...options, uninstall: v }), options.wipe.goatData, "uninstall")}
          {check("fleet.decommission.leaveMesh", options.leaveMesh, (v) => change({ ...options, leaveMesh: v }), options.wipe.goatData, "leaveMesh")}
          {check("fleet.decommission.forget", options.forgetAcrossFleet, (v) => change({ ...options, forgetAcrossFleet: v }), false, "forget")}
          {check("fleet.decommission.powerOff", options.powerOff === "provider_hook", (v) => change({ ...options, powerOff: v ? "provider_hook" : "none" }), false, "powerOff")}
        </div>

        {shown !== null ? (
          <ol data-decommission-stages={shown.state} style={{ display: "flex", flexDirection: "column", gap: 6, listStyle: "none", margin: 0, padding: 0 }}>
            {shown.stages.map((s) => (
              <li key={s.stage} data-decommission-stage={s.stage} data-status={s.status} style={{ display: "flex", flexDirection: "column", gap: 2 }}>
                <span style={{ display: "flex", gap: 8, justifyContent: "space-between", ...text(13, INK, 500) }}>
                  <span>{webT(STAGE_KEY[s.stage])}</span>
                  <span style={text(12, s.status === "failed" ? "var(--goat2-danger-text, #b42318)" : MUTED)}>{webT(STATUS_KEY[s.status])}</span>
                </span>
                {s.detail ? <span style={text(12, MUTED)}>{s.detail}</span> : null}
              </li>
            ))}
          </ol>
        ) : (
          <div role="note" style={text(12, FAINT)}>{webT("fleet.decommission.previewFirst")}</div>
        )}
        {preview !== null && live === null && wipePaths(preview).length > 0 ? (
          <div data-decommission-paths="" style={{ display: "flex", flexDirection: "column", gap: 2 }}>
            <span style={text(12, MUTED, 500)}>{webT("fleet.decommission.pathsTitle")}</span>
            {wipePaths(preview).map((p) => (
              <code key={p} style={text(12, INK)}>{p}</code>
            ))}
          </div>
        ) : null}

        {preview !== null && !locked ? (
          <label style={{ display: "flex", flexDirection: "column", gap: 6 }}>
            <span style={text(12, MUTED, 500)}>{webT("fleet.decommission.confirmLabel", { nodeId: machineId })}</span>
            <input
              data-decommission-confirm=""
              value={confirm}
              disabled={busy}
              autoComplete="off"
              spellCheck={false}
              onChange={(e) => setConfirm(e.target.value)}
              style={{ borderRadius: 8, height: 30, paddingInline: 10, ...text(13, INK) }}
            />
          </label>
        ) : null}

        {error !== null ? (
          <div role="alert" style={text(13, "var(--goat2-danger-text, #b42318)")}><HostErrorText message={error} /></div>
        ) : null}

        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button onClick={onClose} disabled={busy}>{webT(locked ? "fleet.decommission.close" : "fleet.decommission.cancel")}</Button>
          {live !== null && isDecommissionActive(live.state) ? (
            <Button danger actionId="decommission-abort" onClick={() => void call({ kind: "abort" })} disabled={busy}>{webT("fleet.decommission.abort")}</Button>
          ) : null}
          {!locked ? (
            <>
              <Button actionId="decommission-preview" onClick={() => void call({ kind: "preview" })} disabled={busy}>
                {busy && preview === null ? webT("fleet.decommission.previewing") : webT("fleet.decommission.preview")}
              </Button>
              <Button danger actionId="decommission-run" onClick={() => void call({ kind: "run", confirm })} disabled={!canRun}>
                {webT("fleet.decommission.start")}
              </Button>
            </>
          ) : null}
        </div>
      </div>
    </div>
  );
}
