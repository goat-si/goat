// GOAT 2 host_status supplies disk measurements, but no storage scan or cleanup RPC.
import { HostDiskPressure, type StorageUsageReport, type StorageCleanInput, type StorageCleanResult, type ServerGetStorageUsageInput } from "@goat2/contracts";
import * as Schema from "effect/Schema";
import * as Option from "effect/Option";
import * as Cause from "effect/Cause";
import { AsyncResult, Atom } from "effect/reactivity";
import type { HostStatus } from "./host/hostStatus";
import type { AtomCommandResult, EnvironmentAtomCommand } from "~/runtime-overrides/client-runtime/state/runtime.ts";
import type { EnvironmentId } from "@goat2/contracts";
import { GOAT2_ENVIRONMENT_ID } from "./environment";

type Target<I> = { readonly environmentId: EnvironmentId; readonly input: I };
type Port = { watch: (cb: (status: HostStatus | null) => void) => () => void };
let port: Port | null = null;
const listeners = new Set<() => void>();
export function installDiskUsagePort(next: Port | null) {
  port = next;
  for (const listener of listeners) listener();
}

const decodeDisk = Schema.decodeUnknownOption(HostDiskPressure);

export function mapDiskPressure(status: HostStatus | null): HostDiskPressure | null {
  const disk = status?.disk;
  if (!disk) return null;
  const level = disk.level === "warning" ? "elevated" : disk.level;
  if (level !== "ok" && level !== "elevated" && level !== "critical") return null;
  // v1's HostDiskPressure carries the volume path, which neither DiskUsageSettings nor the notice displays; GOAT 2's
  // host_status has none. A value this client cannot read is unknown: this runs inside the host-status watcher loop,
  // where a throw would stop the other watchers (P5-U2 review).
  const decoded = decodeDisk({ ...disk, level, path: "Not reported by host" });
  return Option.isSome(decoded) ? decoded.value : null;
}

const diskFamily = Atom.family((environmentId: string) => Atom.make((get): AsyncResult.AsyncResult<HostDiskPressure | null, Error> => {
  if (environmentId !== GOAT2_ENVIRONMENT_ID) return AsyncResult.failure(Cause.fail(new Error("Unknown environment " + environmentId)));
  let stop = () => {};
  const attach = () => {
    stop();
    get.setSelf(AsyncResult.success(null));
    stop = port?.watch((status) => get.setSelf(AsyncResult.success(mapDiskPressure(status)))) ?? (() => {});
  };
  listeners.add(attach);
  get.addFinalizer(() => { listeners.delete(attach); stop(); });
  attach();
  return AsyncResult.success(null);
}));
export const diskPressureAtom = (environmentId: string) => diskFamily(environmentId);
const unavailable = new Error("Storage scanning and cleanup are not available in GOAT 2.");
const usage: Atom.Atom<AsyncResult.AsyncResult<StorageUsageReport, Error>> = Atom.make(AsyncResult.failure<StorageUsageReport, Error>(Cause.fail(unavailable)));
export const storageUsageAtom = () => usage;
const denied = Atom.make(false);
function unavailableCommand<I, A>(label: string): EnvironmentAtomCommand<Target<I>, A, Error> {
  return { label, permissionAtom: () => denied, run: async (): Promise<AtomCommandResult<A, Error>> => AsyncResult.failure(Cause.fail(unavailable)) };
}
export const scanStorage = unavailableCommand<ServerGetStorageUsageInput, StorageUsageReport>("environment-data:server:scan-storage");
export const cleanUpStorageItems = unavailableCommand<StorageCleanInput, StorageCleanResult>("environment-data:server:clean-up-storage-items");
