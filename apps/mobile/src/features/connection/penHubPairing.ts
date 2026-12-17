import { EnvironmentId } from "@goat2/contracts";
import { AsyncResult } from "effect/reactivity";

import type { PenMachine } from "../../connection/penMachines";
import { toPenPairingDecodeError } from "../../connection/penPairing";
import { getMobilePenMachines } from "../../connection/penPairingPlatform";
import { decodeMobilePenPairQr } from "../../connection/penRelays";
import { penPairingServices } from "../../connection/penPairingServices";
import type { SafeGTFn } from "../../i18n/safeGT";
import { type ConnectHubIntent, finishHubPairing } from "./connectHubIntent";

// These run outside the pairing screen: React Compiler cannot compile value blocks inside its try/catch.

/** Only a saved Pen identity can bind a new invite (or a resumed attempt) to an Add route screen. */
export async function verifyPenRoute(
  routeFor: EnvironmentId,
  payload: string,
  resumeNodeId: string | undefined,
  gt: SafeGTFn,
) {
  const handle = await getMobilePenMachines();
  const machines = await handle.list();
  const expected = machines.find((machine) => machine.environmentId === routeFor);
  if (!expected) {
    throw new Error(gt("GOAT cannot verify this machine. Pair it separately before adding a route."));
  }
  let nodeId = resumeNodeId;
  if (!nodeId) {
    const compiledRelays = await penPairingServices().loadPairingRelays();
    let qr: ReturnType<typeof decodeMobilePenPairQr>;
    try {
      qr = decodeMobilePenPairQr(payload, { compiledRelays, nowSeconds: Math.floor(Date.now() / 1000) });
    } catch (error) {
      // The same decode error as a pairing, so the screen explains it (expired, version, relay...).
      throw toPenPairingDecodeError(error);
    }
    qr.secret.fill(0);
    nodeId = qr.nodeId;
  }
  if (nodeId !== expected.nodeId) {
    throw new Error(gt("This QR code is for a different machine. Scan the code shown on {machine}.", {
      machine: expected.label ?? expected.nodeId,
    }));
  }
}

/** Saves the new hub, then offers to remove the one it replaces (Change hub only). */
export async function rememberAndReplaceHub(input: {
  readonly pairedEnvironmentId: EnvironmentId;
  readonly intent: ConnectHubIntent;
  readonly replaceEnvironmentId: EnvironmentId | null;
  readonly remember: (value: { intent: ConnectHubIntent; pairedEnvironmentId: EnvironmentId }) => Promise<void>;
  readonly removeEnvironment: (id: EnvironmentId) => Promise<AsyncResult.AsyncResult<unknown, unknown>>;
  readonly confirmRemoval: (id: EnvironmentId) => Promise<boolean>;
  readonly isCurrent: () => boolean;
}): Promise<"done" | "stale" | "removal-failed"> {
  if (!input.isCurrent()) return "stale";
  await input.remember({ intent: input.intent, pairedEnvironmentId: input.pairedEnvironmentId });
  if (!input.isCurrent()) return "stale";
  const completion = await finishHubPairing(input);
  if (!input.isCurrent()) return "stale";
  return completion.removalFailed ? "removal-failed" : "done";
}

/**
 * After a Pen pairing for a hub: once the machine's identity is complete, makes it the hub. Returns the
 * message to show when saving it failed while the attempt is still current, else null. Without a completed
 * identity there is no environment yet, so the old hub stays.
 */
export async function selectPairedPenHub(input: {
  readonly outcome: "completed" | "pending" | "refused";
  readonly machineNodeId: string | undefined;
  readonly machines: ReadonlyArray<PenMachine> | undefined;
  readonly complete: (environmentId: EnvironmentId) => Promise<boolean>;
  readonly fallbackError: string;
  readonly isCurrent: () => boolean;
  /** Reads the machine list again, so a removed old hub leaves the screen. */
  readonly refresh: () => Promise<unknown>;
}): Promise<string | null> {
  if (input.outcome !== "completed" || !input.machineNodeId) return null;
  try {
    // The screen's refresh returns undefined when it failed; read the stored machines directly then.
    const machines = input.machines ?? (await (await getMobilePenMachines()).list());
    const paired = machines.find((machine) => machine.nodeId === input.machineNodeId);
    if (!paired?.environmentId || paired.refusedAt !== undefined) return null;
    if (await input.complete(EnvironmentId.make(paired.environmentId))) void input.refresh();
    return null;
  } catch (error) {
    if (!input.isCurrent()) return null;
    return error instanceof Error ? error.message : input.fallbackError;
  }
}
