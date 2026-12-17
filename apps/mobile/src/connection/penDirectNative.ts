// The Pen native calls the Direct connection section makes (Part 8 TS-4), outside the component so React Compiler
// compiles it (it does not lower import()). The phone's network signals come from the Go-free native shell
// (penShell.ts); the Go module loads only to forget a relay win Go itself recorded.
import type { LanDiscoveryStatus } from "@goat/mobile-pen-native";
import { loadPenNative } from "../native/lazyNativeModules";
import { loadPenShell } from "./penShell";
import { activeRustPenAdapter } from "./penTransportBridge";

/** Whether this phone holds a Tailscale address; null when unknown (a hint, never proof). */
export async function readPhoneTailnet(): Promise<boolean | null> {
  try {
    return await (await loadPenShell()).localTailnet();
  } catch {
    return null;
  }
}

/** What LAN discovery knows of one machine (zeroDirectCause); null on an older native build or a failed read. */
export async function readLanDiscovery(nodeId: string): Promise<LanDiscoveryStatus | null> {
  try {
    return await (await loadPenShell()).lanDiscoveryStatus(nodeId);
  } catch {
    return null;
  }
}

/**
 * Gives one machine's direct candidates their head start on its next dial (the person asked to try direct), in both
 * transports: the Rust one keeps its own record of relay wins, and Go has one only when this process made a Go dial.
 */
export async function forgetMachineRelayWinner(nodeId: string): Promise<void> {
  await Promise.all([
    (async () => {
      try {
        if ((await loadPenShell()).goTransportUsed()) await (await loadPenNative()).forgetNodeRelayWinner(nodeId);
      } catch {
        // An older native build: the next dial still races direct and relay together.
      }
    })(),
    (async () => {
      try {
        await activeRustPenAdapter()?.forgetNodeRelayWinner(nodeId);
      } catch {
        // A Rust build without the call: its next dial still races direct and relay together.
      }
    })(),
  ]);
}

/**
 * The person's "Try direct connection" (Part 8 TS-4): forgets the machine's relay win, then ends its live machine sockets
 * so the supervisor redials at once; the redial gives the direct candidates their head start and still races the relays,
 * so it lands on whichever path authenticates. Answers false when the machine had no live socket to redial.
 */
export async function tryDirectNow(nodeId: string): Promise<boolean> {
  await forgetMachineRelayWinner(nodeId);
  const [{ redialPenMachine }, { resolvePenSocketGovernor }] = await Promise.all([import("./penSocket"), import("./governor-choice")]);
  return redialPenMachine(nodeId, resolvePenSocketGovernor()) > 0;
}
