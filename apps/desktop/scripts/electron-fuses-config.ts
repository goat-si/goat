// Single source of truth for GOAT 2's @electron/fuses policy (Wave 7-2).
//
// 7 Security Locks:
//   0. RunAsNode                            = false  (helpers use the bundled standalone Node)
//   1. EnableCookieEncryption                = true   (OS-backed cookie encryption)
//   2. EnableNodeOptionsEnvironmentVariable  = false  (ignore NODE_OPTIONS in packaged app)
//   3. EnableNodeCliInspectArguments         = false  (ignore --inspect* & SIGUSR1; opt-in via GOAT2_DEV_INSPECT=1)
//   4. EnableEmbeddedAsarIntegrityValidation = true   (verify Info.plist ElectronAsarIntegrity on app.asar)
//   5. OnlyLoadAppFromAsar                   = true   (load app code exclusively from Resources/app.asar)
//   6. GrantFileProtocolExtraPrivileges      = false  (renderer uses goat2(-dev)://app, never privileged file://)
//
import {
  FuseState,
  FuseV1Options,
  FuseVersion,
  getCurrentFuseWire,
  pathToFuseFile,
  type FuseV1Config,
} from "@electron/fuses";
import { COOKIE_ENCRYPTION_FUSE_REQUIRED } from "../src/electron/cookieEncryptionPolicy.ts";

export { FuseState, FuseV1Options, FuseVersion };
export const ELECTRON_FUSE_SENTINEL = "dL7pKGdnNz796PbbjQWNKmHXBZaB9tsX";

export interface ElectronFusePolicyOptions {
  /** Keeps EnableNodeCliInspectArguments enabled for deliberate Dev debugging builds (GOAT2_DEV_INSPECT=1). */
  readonly allowDevInspect?: boolean;
  /** Explicit override for fuse proof tooling. Shipped builds use false. */
  readonly runAsNode?: boolean;
}

export interface ResolvedElectronFusePolicy {
  readonly allowDevInspect: boolean;
  readonly runAsNode: boolean;
  readonly enableCookieEncryption: true;
}

export interface ElectronFuseSpec {
  readonly option: FuseV1Options;
  readonly name: string;
  readonly category: "security-lock" | "decision-b1";
  readonly expected: (policy: ResolvedElectronFusePolicy) => boolean;
  readonly rationale: string;
}

export const ELECTRON_FUSE_SPECS: readonly ElectronFuseSpec[] = [
  {
    option: FuseV1Options.RunAsNode,
    name: "RunAsNode",
    category: "decision-b1",
    expected: (policy) => policy.runAsNode,
    rationale: "All bundled helpers use the shipped standalone Node runtime",
  },
  {
    option: FuseV1Options.EnableCookieEncryption,
    name: "EnableCookieEncryption",
    category: "security-lock",
    expected: (policy) => policy.enableCookieEncryption,
    rationale: "Lock 1/6: encrypt Chromium cookies with OS key storage",
  },
  {
    option: FuseV1Options.EnableNodeOptionsEnvironmentVariable,
    name: "EnableNodeOptionsEnvironmentVariable",
    category: "security-lock",
    expected: () => false,
    rationale: "Lock 2/6: block NODE_OPTIONS injection into the packaged Electron binary",
  },
  {
    option: FuseV1Options.EnableNodeCliInspectArguments,
    name: "EnableNodeCliInspectArguments",
    category: "security-lock",
    expected: (policy) => policy.allowDevInspect,
    rationale: "Lock 3/6: block --inspect* flags and SIGUSR1 (unless GOAT2_DEV_INSPECT=1)",
  },
  {
    option: FuseV1Options.EnableEmbeddedAsarIntegrityValidation,
    name: "EnableEmbeddedAsarIntegrityValidation",
    category: "security-lock",
    expected: () => true,
    rationale: "Lock 4/6: enforce SHA-256 ElectronAsarIntegrity validation of Resources/app.asar",
  },
  {
    option: FuseV1Options.OnlyLoadAppFromAsar,
    name: "OnlyLoadAppFromAsar",
    category: "security-lock",
    expected: () => true,
    rationale: "Lock 5/6: load application code exclusively from Resources/app.asar",
  },
  {
    option: FuseV1Options.GrantFileProtocolExtraPrivileges,
    name: "GrantFileProtocolExtraPrivileges",
    category: "security-lock",
    expected: () => false,
    rationale: "Lock 6/6: drop legacy file:// cross-origin and fetch privileges (custom goat2(-dev):// scheme used)",
  },
] as const;

export function resolveElectronFusePolicy(
  options: ElectronFusePolicyOptions = {},
): ResolvedElectronFusePolicy {
  return {
    allowDevInspect: options.allowDevInspect ?? false,
    runAsNode: options.runAsNode ?? false,
    enableCookieEncryption: COOKIE_ENCRYPTION_FUSE_REQUIRED,
  };
}

/** Parses fuse policy env vars from process env (fails closed on invalid or downgrade values). */
export function parseElectronFuseEnv(env: NodeJS.ProcessEnv): ResolvedElectronFusePolicy {
  const inspect = env.GOAT2_DEV_INSPECT ?? "";
  if (inspect !== "" && inspect !== "1") {
    throw new Error("GOAT2_DEV_INSPECT must be unset or 1");
  }
  const runAsNodeRaw = env.GOAT2_ELECTRON_RUN_AS_NODE ?? "";
  if (runAsNodeRaw !== "" && runAsNodeRaw !== "0") {
    throw new Error("GOAT2_ELECTRON_RUN_AS_NODE must be unset or 0");
  }
  const cookieEncryptionRaw = env.GOAT2_ELECTRON_COOKIE_ENCRYPTION ?? "";
  if (cookieEncryptionRaw !== "" && cookieEncryptionRaw !== "1") {
    throw new Error("GOAT2_ELECTRON_COOKIE_ENCRYPTION must be unset or 1");
  }
  const disableCookieEncryptionRaw = env.GOAT2_DISABLE_COOKIE_ENCRYPTION ?? "";
  if (disableCookieEncryptionRaw !== "" && disableCookieEncryptionRaw !== "0") {
    throw new Error("GOAT2_DISABLE_COOKIE_ENCRYPTION must be unset or 0");
  }
  return {
    allowDevInspect: inspect === "1",
    runAsNode: false,
    enableCookieEncryption: COOKIE_ENCRYPTION_FUSE_REQUIRED,
  };
}

/** Builds the @electron/fuses V1 configuration for flipping fuses before signing. */
export function buildElectronFuseConfig(
  options: ElectronFusePolicyOptions = {},
): FuseV1Config<boolean> {
  const policy = resolveElectronFusePolicy(options);
  return {
    version: FuseVersion.V1,
    resetAdHocDarwinSignature: false,
    [FuseV1Options.RunAsNode]: policy.runAsNode,
    [FuseV1Options.EnableCookieEncryption]: policy.enableCookieEncryption,
    [FuseV1Options.EnableNodeOptionsEnvironmentVariable]: false,
    [FuseV1Options.EnableNodeCliInspectArguments]: policy.allowDevInspect,
    [FuseV1Options.EnableEmbeddedAsarIntegrityValidation]: true,
    [FuseV1Options.OnlyLoadAppFromAsar]: true,
    [FuseV1Options.GrantFileProtocolExtraPrivileges]: false,
  };
}

/** Returns the expected FuseState byte for every managed fuse option. */
export function expectedElectronFuseStates(
  options: ElectronFusePolicyOptions = {},
): ReadonlyArray<{ readonly spec: ElectronFuseSpec; readonly expectedBoolean: boolean; readonly expectedState: FuseState }> {
  const policy = resolveElectronFusePolicy(options);
  return ELECTRON_FUSE_SPECS.map((spec) => {
    const expectedBoolean = spec.expected(policy);
    return {
      spec,
      expectedBoolean,
      expectedState: expectedBoolean ? FuseState.ENABLE : FuseState.DISABLE,
    };
  });
}

export function formatFuseState(state: number | undefined): string {
  if (state === FuseState.ENABLE) return "ENABLE";
  if (state === FuseState.DISABLE) return "DISABLE";
  if (state === FuseState.REMOVED) return "REMOVED";
  if (state === FuseState.INHERIT) return "INHERIT";
  return `UNKNOWN(${String(state)})`;
}

/** Reads the live V1 fuse wire from an Electron .app bundle or binary. */
export async function readElectronFuseWire(
  appPath: string,
): Promise<Readonly<Record<number, number>>> {
  const wire = await getCurrentFuseWire(appPath);
  return wire as unknown as Readonly<Record<number, number>>;
}

/** The file whose bytes carry the fuse wire: a macOS .app's Electron Framework binary, otherwise the binary itself. */
export function electronFuseFile(appPath: string): string {
  return pathToFuseFile(appPath);
}
