// query_usage with machine or fleet for the phone (host_status.remoteUsageLedger, #5272): another machine's CLI token
// and cost ledger, or every reachable machine's merged, with the report naming the machines it covers. Exposed as the
// goat2.scopedUsageLedger session method. A host that does not advertise remoteUsageLedger is never sent machine or
// fleet: it would drop them and answer with its own ledger, which would read as another machine's.
import type { MachineRef } from "@goat2/contracts-rs";
import { parseScopedUsageLedgerCommandValue, type ScopedUsageLedger } from "@goat2/client";
import * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import type { Wire } from "./usageMethods.ts";
import { Goat2CommandError } from "./wire.ts";

/** Session method for {@link queryGoat2ScopedUsageLedger} (goat2Methods, no v1 RPC). */
export const GOAT2_SCOPED_USAGE_LEDGER_METHOD = "goat2.scopedUsageLedger" as const;

/** Bounds the host's own fan-out (20 s for the fleet, 15 s for one machine) plus the trip to the phone. */
export const SCOPED_USAGE_LEDGER_TIMEOUT_MS = 25_000;
/** How long a host may take to send the status that says whether it reads other machines. */
export const SCOPED_USAGE_LEDGER_STATUS_TIMEOUT_MS = 5_000;
/** A refresh rescans every machine it covers (the same fan-out bound, while this host rescans too). */
export const SCOPED_USAGE_LEDGER_REFRESH_TIMEOUT_MS = 30_000;

export type Goat2UsageLedgerTarget = { readonly machine: MachineRef } | { readonly fleet: true };

export interface Goat2ScopedUsageLedgerInput {
  readonly target: Goat2UsageLedgerTarget;
  readonly refresh?: boolean;
}

/**
 * unsupported: the host cannot read other machines' ledgers (an older build); failed: it did not answer in time,
 * refused, or answered without the report of the machines it covers; ready: the ledger and that report.
 */
export type Goat2ScopedUsageLedgerResult =
  | { readonly status: "unsupported" }
  | { readonly status: "failed" }
  | { readonly status: "ready"; readonly ledger: ScopedUsageLedger };

const UNSUPPORTED_CODES = new Set(["unknown_frame", "not_available", "unsupported", "invalid_request"]);

function parseTarget(input: unknown): Goat2ScopedUsageLedgerInput | null {
  if (!input || typeof input !== "object") return null;
  const { target, refresh } = input as { readonly target?: unknown; readonly refresh?: unknown };
  if (!target || typeof target !== "object") return null;
  const record = target as { readonly fleet?: unknown; readonly machine?: unknown };
  const withRefresh = refresh === true ? { refresh: true } : {};
  if (record.fleet === true && record.machine === undefined) return { target: { fleet: true }, ...withRefresh };
  const machine = record.machine as { readonly nodeId?: unknown; readonly name?: unknown } | undefined;
  if (record.fleet === undefined && machine && typeof machine.nodeId === "string" && machine.nodeId.length > 0) {
    const name = typeof machine.name === "string" ? machine.name : machine.nodeId;
    return { target: { machine: { nodeId: machine.nodeId, name } }, ...withRefresh };
  }
  return null;
}

/**
 * host_status.remoteUsageLedger: true or false once a status arrived (a bounded probe asks for one when none has);
 * null when the host sent no status in time, which is a failed read, not an older build.
 */
export function goat2RemoteUsageLedgerSupported(wire: Wire): Effect.Effect<boolean | null> {
  return Effect.gen(function* () {
    const known = wire.remoteCapabilities();
    if (known !== null) return known.remoteUsageLedger === true;
    yield* wire.probe.pipe(Effect.ignore, Effect.timeoutOption(Duration.millis(SCOPED_USAGE_LEDGER_STATUS_TIMEOUT_MS)));
    const after = wire.remoteCapabilities();
    return after === null ? null : after.remoteUsageLedger === true;
  });
}

/** Reads one target once; never fails (every outcome is a status the Usage screen explains). */
export function queryGoat2ScopedUsageLedger(
  wire: Wire,
  input: unknown,
): Effect.Effect<Goat2ScopedUsageLedgerResult> {
  return Effect.gen(function* () {
    const request = parseTarget(input);
    if (request === null) return { status: "failed" } as const;
    const supported = yield* goat2RemoteUsageLedgerSupported(wire);
    if (supported === null) return { status: "failed" } as const;
    if (!supported) return { status: "unsupported" } as const;
    const timeoutMs = request.refresh === true ? SCOPED_USAGE_LEDGER_REFRESH_TIMEOUT_MS : SCOPED_USAGE_LEDGER_TIMEOUT_MS;
    return yield* wire.queryScopedUsage(request.target, { refresh: request.refresh === true }).pipe(
      Effect.timeoutOption(Duration.millis(timeoutMs)),
      Effect.map((answer): Goat2ScopedUsageLedgerResult => {
        if (Option.isNone(answer)) return { status: "failed" };
        const ledger = parseScopedUsageLedgerCommandValue(answer.value);
        return ledger === null ? { status: "failed" } : { status: "ready", ledger };
      }),
      Effect.catch((error: unknown) =>
        Effect.succeed<Goat2ScopedUsageLedgerResult>(
          error instanceof Goat2CommandError && (UNSUPPORTED_CODES.has(error.code) || UNSUPPORTED_CODES.has(error.reason))
            ? { status: "unsupported" }
            : { status: "failed" },
        ),
      ),
    );
  });
}
