// v1 apps/web/src/branding.ts for the lifted About pieces (AboutVersionTitle.tsx). v1's APP_VERSION is the release
// semver from import.meta.env.APP_VERSION; GOAT 2 has no releases yet, so the version is the Dev build stamp the
// desktop preload hands over (window.goat2Host.build, apps/desktop/src/preload.cts): the 12-character goat2 commit
// (v1 DesktopAppIdentity COMMIT_HASH_DISPLAY_LENGTH), "+dirty" when the build had local changes (same label as
// apps/desktop/src/main.ts versionLabel). A page outside the Dev app (web prototype, tests) has no stamp: the
// prototype build's commit when it was built with one (VITE_GOAT2_COMMIT), otherwise "unknown".
import { readHostedBuildStamp } from "../../hosted/hostedVersion.ts";

export interface Goat2BuildStamp {
  readonly commit: string;
  readonly branch: string;
  readonly builtAt: string | null;
  readonly dirty?: boolean;
}

export function readGoat2BuildStamp(): Goat2BuildStamp | null {
  if (typeof window === "undefined") return null;
  const desktopStamp = (window as { goat2Host?: { build?: Goat2BuildStamp | null } }).goat2Host?.build ?? null;
  if (desktopStamp) return desktopStamp;
  const hostedStamp = readHostedBuildStamp();
  if (!hostedStamp) return null;
  return {
    commit: hostedStamp.commit,
    branch: hostedStamp.branch,
    builtAt: hostedStamp.builtAt || null,
  };
}

export function formatGoat2Version(build: Goat2BuildStamp | null, prototypeCommit: string | undefined): string {
  if (build) return `${build.commit}${build.dirty ? "+dirty" : ""}`;
  return prototypeCommit || "unknown";
}

export const APP_BASE_NAME = "GOAT 2";
export const APP_VERSION = formatGoat2Version(readGoat2BuildStamp(), import.meta.env.VITE_GOAT2_COMMIT);
