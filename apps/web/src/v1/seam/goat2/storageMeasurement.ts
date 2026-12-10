// GOAT 2 seam: Settings › Storage › Disk usage › GOAT folders, from the host's read-only measure_storage
// (served when host_status.storageMeasure is true; crates/goat2-host-ws/src/ws/storage_measure.rs). The host measures
// logical file sizes in its own data folder; cloned files count in full, so a size never promises recoverable space.
import { useEffect, useRef, useState } from "react";
import type { StorageMeasurement } from "@goat2/contracts-rs";
import type { HostClient } from "../../../host/client.ts";
import { isHostedBrowserOrigin } from "../../../hosted/hostedRuntime.ts";

export interface StorageMeasurementRow {
  readonly category: string;
  readonly bytes: number;
}

/** Measured categories, largest first; categories with nothing in them are left out. */
export function storageMeasurementRows(measurement: StorageMeasurement): StorageMeasurementRow[] {
  return Object.entries(measurement.categories)
    .filter(([, bytes]) => bytes > 0)
    .map(([category, bytes]) => ({ category, bytes }))
    .sort((a, b) => b.bytes - a.bytes || a.category.localeCompare(b.category));
}

export type StorageMeasurementState =
  | { readonly kind: "idle" }
  | { readonly kind: "measuring"; readonly last: StorageMeasurement | null }
  | { readonly kind: "measured"; readonly measurement: StorageMeasurement }
  | { readonly kind: "failed"; readonly message: string; readonly reason: string | null; readonly last: StorageMeasurement | null };

export interface StorageMeasurementControl {
  /** host_status.storageMeasure: null while unknown or disconnected; false on the hosted web, whose Pen session the
   * host refuses measure_storage on (phone_frame_policy LocalUiOnly in crates/goat2-host-ws/src/ws/phone.rs). */
  readonly capable: boolean | null;
  readonly state: StorageMeasurementState;
  readonly measure: () => void;
}

function lastOf(state: StorageMeasurementState): StorageMeasurement | null {
  return state.kind === "measured" ? state.measurement : state.kind === "idle" ? null : state.last;
}

/** The host's storage measurement capability and one measurement at a time, kept per client. */
export function useStorageMeasurement(client: HostClient | null, hosted: boolean = isHostedBrowserOrigin()): StorageMeasurementControl {
  const [capable, setCapable] = useState<boolean | null>(null);
  const [state, setState] = useState<StorageMeasurementState>({ kind: "idle" });
  const generation = useRef(0);
  // A second click before React renders the measuring state must not send a second scan.
  const inFlight = useRef(false);
  // oxlint-disable-next-line goat/react-effect-budget -- Watches host_status.storageMeasure for the mounted client.
  useEffect(() => {
    generation.current += 1;
    inFlight.current = false;
    setState({ kind: "idle" });
    setCapable(null);
    if (!client || hosted) return;
    return client.watchStorageMeasureCapability(setCapable);
  }, [client, hosted]);
  const measure = () => {
    if (!client || inFlight.current) return;
    inFlight.current = true;
    const started = generation.current;
    const last = lastOf(state);
    setState({ kind: "measuring", last });
    void client.measureStorage().then(
      (result) => {
        if (generation.current !== started) return;
        inFlight.current = false;
        const measurement = result.ok ? result.value?.storageMeasurement : undefined;
        if (measurement) setState({ kind: "measured", measurement });
        else setState({ kind: "failed", message: result.error?.message ?? "", reason: result.error?.reason ?? null, last });
      },
      (error: unknown) => {
        if (generation.current !== started) return;
        inFlight.current = false;
        setState({ kind: "failed", message: error instanceof Error ? error.message : "", reason: null, last });
      },
    );
  };
  return { capable: hosted ? false : capable, state, measure };
}
