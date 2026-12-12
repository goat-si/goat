// @effect-diagnostics nodeBuiltinImport:off - Host-side build automation uses Node subprocess APIs directly.
/**
 * Whether a release build links goat-pen-rs (the phone's Rust library: the Rust client core and the conversation
 * cache), for scripts/mobile-testflight.ts. The artifact and mode checks are apps/mobile/modules/goat-pen-rs/scripts/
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
}
export const goatPenRsLinkState = NodeModule.createRequire(import.meta.url)(
  "../../apps/mobile/modules/goat-pen-rs/scripts/link-state.cjs",
) as GoatPenRsLinkState;

export type GoatPenRsMode = "auto" | "required" | "off";
export type GoatPenRsPreflight = { readonly ok: true } | { readonly ok: false; readonly reason: string };
export interface GoatPenRsPlan {
  /** link: the artifacts match the sources; build: build them first; skip: leave goat-pen-rs out of this build. */
  readonly action: "link" | "build" | "skip";
  readonly message: string;
}

/**
 * Whether this build links goat-pen-rs (the Rust client core and conversation cache). Auto mode builds the artifacts
 * when this Mac can and leaves the module out when it cannot (no Rust iOS targets or no Xcode); required mode
 * (GOAT_MOBILE_REQUIRE_PEN_RS=1) fails instead. A build that starts and fails always fails the release.
 */
export function planGoatPenRs(input: {
  readonly mode: GoatPenRsMode;
  readonly ready: boolean;
  readonly preflight: () => GoatPenRsPreflight;
}): GoatPenRsPlan {
  if (input.mode === "off") return { action: "skip", message: "goat-pen-rs left out (GOAT_MOBILE_LINK_PEN_RS=0)." };
  if (input.ready) return { action: "link", message: "goat-pen-rs: the iOS artifacts match the sources; linking them." };
  const preflight = input.preflight();
  if (preflight.ok) {
    return { action: "build", message: "goat-pen-rs: building the iOS artifacts (build-goat-pen-rs.sh ios)." };
  }
  if (input.mode === "required") {
    throw new Error(
      `goat-pen-rs is required (GOAT_MOBILE_REQUIRE_PEN_RS=1) but this Mac cannot build it: ${preflight.reason}`,
    );
  }
  return {
    action: "skip",
    message: `goat-pen-rs left out of this build: ${preflight.reason} The app runs without the Rust client core and conversation cache; set GOAT_MOBILE_REQUIRE_PEN_RS=1 to fail instead.`,
  };
}

/** build-goat-pen-rs.sh preflight ios: exit 3 means a toolchain piece is missing (its reason on stderr). */
/**
 * The goat-pen-rs settings prebuild runs with, so the plugin links exactly what the plan decided: a skip leaves the
 * module out even if older artifacts look ready, a link or build is strict, so artifacts that are not ready fail.
 */
export function goatPenRsPrebuildSettings(plan: GoatPenRsPlan): {
  readonly GOAT_MOBILE_LINK_PEN_RS: "0" | undefined;
  readonly GOAT_MOBILE_REQUIRE_PEN_RS: "1" | undefined;
} {
  return plan.action === "skip"
    ? { GOAT_MOBILE_LINK_PEN_RS: "0", GOAT_MOBILE_REQUIRE_PEN_RS: undefined }
    : { GOAT_MOBILE_LINK_PEN_RS: undefined, GOAT_MOBILE_REQUIRE_PEN_RS: "1" };
}

/** build-goat-pen-rs.sh preflight ios: exit 3 means a toolchain piece is missing (its reason on stderr). */
export function goatPenRsPreflight(env: NodeJS.ProcessEnv): GoatPenRsPreflight {
  const result = NodeChildProcess.spawnSync(GOAT_PEN_RS_BUILD, ["preflight", "ios"], { encoding: "utf8", env });
  if (result.status === 0) return { ok: true };
  const reason = (result.stderr || result.stdout || "").trim().replace(/^build-goat-pen-rs: /, "");
  if (result.status === 3) return { ok: false, reason: reason.endsWith(".") ? reason : `${reason}.` };
  throw new Error(`build-goat-pen-rs.sh preflight ios failed (${result.status ?? result.signal}): ${reason}`);
}

