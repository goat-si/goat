// Settings › Machines › On this machine › "Labs: Rust Pen" (Phase 4a-1, docs/design/devlog/2026-12-19-pen-host-rust-phase4a-1-service-and-labs.md):
// the person's choice of Pen implementation for this machine (HostSettings.penImpl), what the host runs now
// (host_status.penImpl), and why the two differ. GOAT_PEN_IMPL in the host's environment wins over the switch, and a
// change applies at the host's next start, so the row says which of those holds instead of pretending it switched.
import { useRef, useState, useSyncExternalStore } from "react";
import type { PenImplChoice, PenImplStatus } from "@goat2/contracts-rs";
import type { HostClient } from "../../host/client.ts";
import { useWebT, type WebTranslationKey } from "../../i18n/index.ts";
import { FAINT, MachineSwitch, Row, mText } from "./MachineControls.tsx";

/** What the row needs of a host, as an external store: the status it runs, the person's setting, and a save. */
export interface PenImplLabsSource {
  readonly subscribe: (cb: () => void) => () => void;
  /** host_status.penImpl; null until the host reports it, and on a host without it. */
  readonly status: () => PenImplStatus | null;
  /** HostSettings.penImpl ("go" when absent); null until the settings arrive. */
  readonly setting: () => PenImplChoice | null;
  readonly save: (choice: PenImplChoice) => Promise<{ readonly ok: boolean; readonly message?: string }>;
}

type PenImplClient = Pick<HostClient, "watchHostStatus" | "watchSettings" | "updateSettings">;

const sources = new WeakMap<PenImplClient, PenImplLabsSource>();

/** The row's source on a host client (one per client): host_status.penImpl, HostSettings.penImpl and
 * update_settings({ penImpl }). */
export function penImplSource(client: PenImplClient): PenImplLabsSource {
  const existing = sources.get(client);
  if (existing) return existing;
  let status: PenImplStatus | null = null;
  let setting: PenImplChoice | null = null;
  const source: PenImplLabsSource = {
    subscribe: (cb) => {
      const stopStatus = client.watchHostStatus((s) => {
        status = s?.penImpl ?? null;
        cb();
      });
      const stopSetting = client.watchSettings((s) => {
        setting = s === null ? null : (s.penImpl ?? "go");
        cb();
      });
      return () => {
        stopStatus();
        stopSetting();
      };
    },
    status: () => status,
    setting: () => setting,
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

/**
 * The status the row shows, or null when it has nothing to add (Go, chosen and running: the default). A Rust selection
 * that is not running (host_status.penImpl.blocked, Phase 4a-2: no goat2-pen-rust in this GOAT, or no healthy Rust
 * daemon yet) is said as such, never as "runs the Rust version".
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
  if (setting !== status.active) {
    return setting === "rust" ? "settings.machines.penImpl.restartRust" : "settings.machines.penImpl.restartGo";
  }
  return status.active === "rust" ? (blocked ?? "settings.machines.penImpl.runningRust") : null;
}

export function PenImplLabsRow({ source }: { readonly source: PenImplLabsSource }) {
  const webT = useWebT();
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
          </div>
        )
      }
    />
  );
}
