// Settings › Machines › On this machine › "Labs: Rust Pen" (Phase 4a-1, docs/design/devlog/2026-12-19-pen-host-rust-phase4a-1-service-and-labs.md):
// the person's choice of Pen implementation for this machine (HostSettings.penImpl), what the host runs now
// (host_status.penImpl), and why the two differ. GOAT_PEN_IMPL in the host's environment wins over the switch, and a
// change applies at the host's next start, so the row says which of those holds instead of pretending it switched.
// Rust is the default since Phase 4b (docs/design/devlog/2026-12-23-rust-pen-default-go-fallback.md): the switch is on for
// everyone who never touched it, off opts out to Go until a later update removes it, and a host that fell back to Go by
// itself says why.
import { useRef, useState, useSyncExternalStore } from "react";
import type { PenImplChoice, PenImplStatus } from "@goat2/contracts-rs";
import type { HostClient } from "../../host/client.ts";
import { useWebT, type WebTranslationKey } from "../../i18n/index.ts";
import { useNavigate } from "~/npm-shims/tanstack-react-router.tsx";
import { FAINT, INK, MONO, MachineSwitch, Row, mText } from "./MachineControls.tsx";

const DIAGNOSTICS_PATH = "/settings/diagnostics";

/** What the row needs of a host, as an external store: the status it runs, the person's setting, and a save. */
export interface PenImplLabsSource {
  readonly subscribe: (cb: () => void) => () => void;
  /** host_status.penImpl; null until the host reports it, and on a host without it. */
  readonly status: () => PenImplStatus | null;
  /** HostSettings.penImpl ("rust" when absent); null until the settings arrive. */
  readonly setting: () => PenImplChoice | null;
  readonly save: (choice: PenImplChoice) => Promise<{ readonly ok: boolean; readonly message?: string }>;
}

type PenImplClient = Pick<HostClient, "watchHostStatus" | "watchSettings" | "updateSettings">;

const sources = new WeakMap<PenImplClient, PenImplLabsSource>();

/** What a settings feed without penImpl means: Rust, except on a host from before Phase 4b, whose default was Go. Only that
 * one says it runs Go by default without having fallen back. */
function absentChoice(status: PenImplStatus | null): PenImplChoice {
  return status?.active === "go" && status.source === "default" && status.fallbackReason === undefined ? "go" : "rust";
}

/** The row's source on a host client (one per client): host_status.penImpl, HostSettings.penImpl and
 * update_settings({ penImpl }). */
export function penImplSource(client: PenImplClient): PenImplLabsSource {
  const existing = sources.get(client);
  if (existing) return existing;
  let status: PenImplStatus | null = null;
  let stored: PenImplChoice | undefined | null = null;
  const source: PenImplLabsSource = {
    subscribe: (cb) => {
      const stopStatus = client.watchHostStatus((s) => {
        status = s?.penImpl ?? null;
        cb();
      });
      const stopSetting = client.watchSettings((s) => {
        stored = s === null ? null : s.penImpl;
        cb();
      });
      return () => {
        stopStatus();
        stopSetting();
      };
    },
    status: () => status,
    setting: () => (stored === undefined ? absentChoice(status) : stored),
    save: async (choice) => {
      const result = await client.updateSettings({ penImpl: choice });
      return result.ok ? { ok: true } : { ok: false, message: result.error?.message ?? "" };
    },
  };
  sources.set(client, source);
  return source;
}

const NONE: PenImplLabsSource = {
  subscribe: () => () => {},
  status: () => null,
  setting: () => null,
  save: async () => ({ ok: false }),
};

/** host_status.penImpl of this client's host (null on a host that does not report it), with the row's source. */
export function usePenImplStatus(client: PenImplClient | null): { readonly source: PenImplLabsSource; readonly status: PenImplStatus } | null {
  const source = client === null ? NONE : penImplSource(client);
  const status = useSyncExternalStore(source.subscribe, source.status, source.status);
  return status === null ? null : { source, status };
}

const FALLBACK_NOTES: Record<NonNullable<PenImplStatus["fallbackReason"]>, WebTranslationKey> = {
  binaryMissing: "settings.machines.penImpl.fallbackMissing",
  startFailed: "settings.machines.penImpl.fallbackStart",
  swapFailed: "settings.machines.penImpl.fallbackSwap",
};

/** Whether the row explains a fallback: the host runs Go in place of the Rust that is still chosen. */
function showsFallback(status: PenImplStatus, setting: PenImplChoice): boolean {
  return status.fallbackReason !== undefined && setting === "rust";
}

/**
 * The status the row shows, or null when it has nothing to add (Rust, chosen and running: the default). A Rust selection
 * that is not running yet (host_status.penImpl.blocked, Phase 4a-2) and a fallback to Go
 * (host_status.penImpl.fallbackReason, Phase 4b) are said as such.
 */
export function penImplNoteKey(status: PenImplStatus, setting: PenImplChoice): WebTranslationKey | null {
  const blocked: WebTranslationKey | null =
    status.active !== "rust" || status.blocked === undefined
      ? null
      : status.blocked === "binaryMissing"
        ? "settings.machines.penImpl.missingRust"
        : "settings.machines.penImpl.notRunningRust";
  if (status.source === "env") {
    return blocked ?? (status.active === "rust" ? "settings.machines.penImpl.envRust" : "settings.machines.penImpl.envGo");
  }
  if (status.fallbackReason !== undefined && showsFallback(status, setting)) return FALLBACK_NOTES[status.fallbackReason];
  if (setting !== status.active) {
    return setting === "rust" ? "settings.machines.penImpl.restartRust" : "settings.machines.penImpl.restartGo";
  }
  return status.active === "rust" ? blocked : "settings.machines.penImpl.runningGo";
}

/** What Settings › Developer says about Pen: the program that runs, and why when it is not a healthy Rust or the opt-out. */
export function penDiagnostics(status: PenImplStatus): { readonly program: string; readonly noteKey: WebTranslationKey | null; readonly detail: string | null } {
  const troubled = status.fallbackReason !== undefined || status.blocked !== undefined;
  return {
    program: status.active === "rust" ? "goat2-pen-rust" : "goat2-pen",
    noteKey: troubled ? penImplNoteKey(status, "rust") : null,
    detail: status.fallbackDetail ?? null,
  };
}

export function PenImplLabsRow({ source }: { readonly source: PenImplLabsSource }) {
  const webT = useWebT();
  const navigate = useNavigate();
  const status = useSyncExternalStore(source.subscribe, source.status, source.status);
  const setting = useSyncExternalStore(source.subscribe, source.setting, source.setting);
  const [pending, setPending] = useState<PenImplChoice | null>(null);
  const [saveError, setSaveError] = useState<string | null>(null);
  // Only the latest save's answer counts: an older one answering late must not undo a newer choice.
  const saveSeq = useRef(0);
  // The choice shows at once and stays until the settings feed carries it.
  if (pending !== null && pending === setting) setPending(null);
  if (status === null || setting === null) return null;
  const shown = pending ?? setting;
  const change = async (next: boolean) => {
    const choice: PenImplChoice = next ? "rust" : "go";
    setPending(choice);
    setSaveError(null);
    const seq = ++saveSeq.current;
    const result = await source.save(choice);
    if (seq !== saveSeq.current) return;
    if (!result.ok) {
      setPending(null);
      setSaveError(webT("settings.machines.penImpl.saveFailed", { message: result.message ?? "" }));
    }
  };
  const key = penImplNoteKey(status, shown);
  const notes = [...(key === null ? [] : [webT(key)]), ...(saveError === null ? [] : [saveError])];
  const fellBack = showsFallback(status, shown);
  const title = webT("settings.machines.penImpl.title");
  return (
    <Row
      title={title}
      line={webT("settings.machines.penImpl.line")}
      last
      control={<MachineSwitch on={shown === "rust"} label={title} testId="pen-impl" onChange={(next) => void change(next)} />}
      extra={
        notes.length === 0 ? undefined : (
          <div data-pen-impl-notes="" style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            {notes.map((note) => (
              <div key={note} role="status" style={mText(12, 16, FAINT)}>
                {note}
              </div>
            ))}
            {!fellBack || status.fallbackDetail === undefined ? null : (
              <code data-pen-impl-detail="" style={{ ...mText(12, 16, FAINT), fontFamily: MONO, overflowWrap: "anywhere" }}>
                {status.fallbackDetail}
              </code>
            )}
            {!fellBack ? null : (
              <button
                type="button"
                data-machine-control="pen-impl-diagnostics"
                onClick={() => navigate({ to: DIAGNOSTICS_PATH })}
                style={{
                  all: "unset",
                  alignSelf: "start",
                  borderRadius: "var(--radius-mark)",
                  boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset",
                  cursor: "pointer",
                  outline: "revert",
                  paddingBlock: 3,
                  paddingInline: 8,
                  ...mText(12, 16, INK, 500),
                }}
              >
                {webT("settings.machines.penImpl.openDiagnostics")}
              </button>
            )}
          </div>
        )
      }
    />
  );
}
