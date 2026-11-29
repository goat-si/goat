// Electron fuses for GOAT 2 (Dev) (owner 2026-11-30): the installed app must never take a Node
// inspector from another process. EnableNodeCliInspectArguments off makes Electron ignore --inspect*
// flags and stops SIGUSR1 (process._debugProcess) from opening the main process inspector, so a lane's
// probe can't attach to Dev and leave a dialog that blocks the next install. GOAT2_DEV_INSPECT=1 at
// build time keeps the inspector for a deliberate debugging build. Run before signing: flipping fuses
// changes the Electron Framework binary.
// Usage: node apps/desktop/scripts/set-electron-fuses.ts "<path to .app>"
import { FuseState, FuseV1Options, FuseVersion, flipFuses, getCurrentFuseWire } from "@electron/fuses";

const app = process.argv[2];
if (app === undefined) {
  console.error("usage: set-electron-fuses.ts <app>");
  process.exit(2);
}
const inspect = process.env.GOAT2_DEV_INSPECT ?? "";
if (inspect !== "" && inspect !== "1") {
  console.error("GOAT2_DEV_INSPECT must be unset or 1");
  process.exit(2);
}
const allowInspect = inspect === "1";

await flipFuses(app, {
  version: FuseVersion.V1,
  resetAdHocDarwinSignature: false,
  [FuseV1Options.EnableNodeCliInspectArguments]: allowInspect,
});

// Read the wire back: the build must not ship an inspector it did not ask for.
const wire = await getCurrentFuseWire(app);
const state = wire[FuseV1Options.EnableNodeCliInspectArguments];
const want = allowInspect ? FuseState.ENABLE : FuseState.DISABLE;
if (state !== want) {
  console.error(`EnableNodeCliInspectArguments is ${String(state)}, expected ${String(want)}`);
  process.exit(1);
}
console.log(allowInspect ? "fuses: Node inspector allowed (GOAT2_DEV_INSPECT=1)" : "fuses: Node inspector off (--inspect and SIGUSR1 ignored)");
