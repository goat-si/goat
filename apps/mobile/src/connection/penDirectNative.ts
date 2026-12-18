// The Pen native calls the Direct connection section makes (Part 8 TS-4), outside the component so React Compiler
// compiles it (it does not lower import()). The phone's network signals come from the Go-free native shell
// (penShell.ts); relay wins live in the Rust transport (mobile Pen L3-A).
import type { LanDiscoveryStatus } from "./penNativeTypes";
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
 * Gives one machine's direct candidates their head start on its next dial (the person asked to try direct): the Rust
 * transport forgets its record of the machine's relay win.
 */
export async function forgetMachineRelayWinner(nodeId: string): Promise<void> {
  try {
    await activeRustPenAdapter()?.forgetNodeRelayWinner(nodeId);
  } catch {
    // A Rust build without the call: its next dial still races direct and relay together.
  }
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
