// The Pen native calls the Direct connection section makes (Part 8 TS-4), outside the component so React Compiler
// compiles it (it does not lower import()).

/** Whether this phone holds a Tailscale address; null when unknown (a hint, never proof). */
export async function readPhoneTailnet(): Promise<boolean | null> {
  try {
    return await (await import("@goat/mobile-pen-native")).localTailnet();
  } catch {
    return null;
  }
}

/** Gives one machine's direct candidates their head start on its next dial (the person asked to try direct). */
export async function forgetMachineRelayWinner(nodeId: string): Promise<void> {
  try {
    await (await import("@goat/mobile-pen-native")).forgetNodeRelayWinner(nodeId);
  } catch {
    // An older native build: the next dial still races direct and relay together.
  }
}
