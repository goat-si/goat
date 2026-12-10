// Electron fuses for GOAT 2 (Wave 7-2): locks all 6 security fuses and keeps Decision B1 (RunAsNode) on for the
// helpers the host runs as the app's binary in Node mode (see electron-fuses-config.ts).
//
// Security locks applied before signing (flipping fuses modifies Electron Framework):
//   1. EnableCookieEncryption                = true
//   2. EnableNodeOptionsEnvironmentVariable  = false
//   3. EnableNodeCliInspectArguments         = false (or true only when GOAT2_DEV_INSPECT=1)
//   4. EnableEmbeddedAsarIntegrityValidation = true
//   5. OnlyLoadAppFromAsar                   = true
//   6. GrantFileProtocolExtraPrivileges      = false
// Decision B1:
//   - RunAsNode = true (scripts/build-dev-app.sh refuses GOAT2_ELECTRON_RUN_AS_NODE=0: the helpers would not start)
//
// Usage: node apps/desktop/scripts/set-electron-fuses.ts "<path to .app>"
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { flipFuses, getCurrentFuseWire } from "@electron/fuses";
import {
  buildElectronFuseConfig,
  expectedElectronFuseStates,
  formatFuseState,
  parseElectronFuseEnv,
  type ElectronFusePolicyOptions,
  type ResolvedElectronFusePolicy,
  resolveElectronFusePolicy,
} from "./electron-fuses-config.ts";

export interface ApplyElectronFusesResult {
  readonly policy: ResolvedElectronFusePolicy;
  readonly sentinelsFlipped: number;
  readonly states: ReadonlyArray<{ readonly name: string; readonly state: string }>;
}

/** Flips the 6 security locks + Decision B1 RunAsNode and reads back the wire to prove every state. */
export async function applyElectronFuses(
  appPath: string,
  options: ElectronFusePolicyOptions = {},
): Promise<ApplyElectronFusesResult> {
  const policy = resolveElectronFusePolicy(options);
  const config = buildElectronFuseConfig(policy);
  const sentinelsFlipped = await flipFuses(appPath, config);

  const wire = await getCurrentFuseWire(appPath);
  const wireRecord = wire as unknown as Readonly<Record<number, number>>;
  const expected = expectedElectronFuseStates(policy);
  const mismatches: string[] = [];
  const states: Array<{ readonly name: string; readonly state: string }> = [];

  for (const item of expected) {
    const actual = wireRecord[item.spec.option];
    states.push({ name: item.spec.name, state: formatFuseState(actual) });
    if (actual !== item.expectedState) {
      mismatches.push(
        `${item.spec.name} is ${formatFuseState(actual)}, expected ${formatFuseState(item.expectedState)}`,
      );
    }
  }

  if (mismatches.length > 0) {
    throw new Error(`Electron fuse read-back mismatch:\n  ${mismatches.join("\n  ")}`);
  }

  return { policy, sentinelsFlipped, states };
}

function isMainModule(): boolean {
  const entry = process.argv[1];
  return entry !== undefined && resolve(entry) === fileURLToPath(import.meta.url);
}

if (isMainModule()) {
  const app = process.argv[2];
  if (app === undefined) {
    console.error("usage: set-electron-fuses.ts <app>");
    process.exit(2);
  }
  let policy: ResolvedElectronFusePolicy;
  try {
    policy = parseElectronFuseEnv(process.env);
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exit(2);
  }
  const result = await applyElectronFuses(app, policy);
  const summary = result.states.map((s) => `${s.name}=${s.state}`).join(", ");
  console.log(`fuses: verified (${result.sentinelsFlipped} slice(s)): ${summary}`);
}
