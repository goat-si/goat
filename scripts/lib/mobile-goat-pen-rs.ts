// @effect-diagnostics nodeBuiltinImport:off - Host-side build automation uses Node subprocess APIs directly.
/**
 * How a release build links goat-pen-rs (the phone's Rust library: the Pen transport and services, the client core and
 * the conversation cache; required since mobile Pen L3-A), for scripts/mobile-testflight.ts. The artifact and mode checks are apps/mobile/modules/goat-pen-rs/scripts/
 * link-state.cjs, the same ones the prebuild plugin applies.
 */
import * as NodeChildProcess from "node:child_process";
import * as NodeModule from "node:module";
import * as NodePath from "node:path";
import * as NodeURL from "node:url";

const REPO_ROOT = NodePath.resolve(NodePath.dirname(NodeURL.fileURLToPath(import.meta.url)), "../..");
export const GOAT_PEN_RS_BUILD = NodePath.join(REPO_ROOT, "apps/mobile/modules/goat-pen-rs/scripts/build-goat-pen-rs.sh");

/** modules/goat-pen-rs/scripts/link-state.cjs: the same link decision the prebuild plugin makes. */
interface GoatPenRsLinkState {
  readonly linkMode: (env: NodeJS.ProcessEnv) => GoatPenRsMode;
  readonly artifactState: (platform: "ios") => { readonly ready: boolean; readonly problems: ReadonlyArray<string> };
  readonly sourceFingerprint: (repoRoot?: string) => string;
}
export const goatPenRsLinkState = NodeModule.createRequire(import.meta.url)(
  "../../apps/mobile/modules/goat-pen-rs/scripts/link-state.cjs",
) as GoatPenRsLinkState;

export type GoatPenRsMode = "auto" | "required" | "off";
export type GoatPenRsPreflight = { readonly ok: true } | { readonly ok: false; readonly reason: string };
export interface GoatPenRsPlan {
  /** link: the artifacts match the sources; build: build them first. */
  readonly action: "link" | "build";
  readonly message: string;
}

/**
 * How this build links goat-pen-rs (the Rust Pen transport and services, client core and conversation cache). Every build
 * links it (mobile Pen L3-A: the app runs Pen on Rust only): artifacts that match the sources are linked, missing or
 * stale ones are built when this Mac can, and otherwise the release fails, as does GOAT_MOBILE_LINK_PEN_RS=0. A build
 * that starts and fails always fails the release.
 */
export function planGoatPenRs(input: {
  readonly mode: GoatPenRsMode;
  readonly ready: boolean;
  readonly preflight: () => GoatPenRsPreflight;
}): GoatPenRsPlan {
  if (input.mode === "off") {
    throw new Error("GOAT_MOBILE_LINK_PEN_RS=0 is not supported: every build links goat-pen-rs (the app runs Pen on Rust only).");
  }
  if (input.ready) return { action: "link", message: "goat-pen-rs: the iOS artifacts match the sources; linking them." };
  const preflight = input.preflight();
  if (preflight.ok) {
    return { action: "build", message: "goat-pen-rs: building the iOS artifacts (build-goat-pen-rs.sh ios)." };
  }
  throw new Error(`goat-pen-rs is required but this Mac cannot build it: ${preflight.reason}`);
}

/** The goat-pen-rs settings prebuild runs with: always strict, so artifacts that are not ready fail the prebuild. */
export function goatPenRsPrebuildSettings(): {
  readonly GOAT_MOBILE_LINK_PEN_RS: undefined;
  readonly GOAT_MOBILE_REQUIRE_PEN_RS: "1";
} {
  return { GOAT_MOBILE_LINK_PEN_RS: undefined, GOAT_MOBILE_REQUIRE_PEN_RS: "1" };
}

/** build-goat-pen-rs.sh preflight ios: exit 3 means a toolchain piece is missing (its reason on stderr). */
export function goatPenRsPreflight(env: NodeJS.ProcessEnv): GoatPenRsPreflight {
  const result = NodeChildProcess.spawnSync(GOAT_PEN_RS_BUILD, ["preflight", "ios"], { encoding: "utf8", env });
  if (result.status === 0) return { ok: true };
  const reason = (result.stderr || result.stdout || "").trim().replace(/^build-goat-pen-rs: /, "");
  if (result.status === 3) return { ok: false, reason: reason.endsWith(".") ? reason : `${reason}.` };
  throw new Error(`build-goat-pen-rs.sh preflight ios failed (${result.status ?? result.signal}): ${reason}`);
}
