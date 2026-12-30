// Desktop bundles and the Rust release updater use the same stable and nightly tag grammar.
import { compareSemverVersions, parseSemver } from "@goat2/client/semver";

const COMPONENT = "(?:0|[1-9][0-9]*)";
const RELEASE_TAG = new RegExp(`^goat2-v(${COMPONENT}\\.${COMPONENT}\\.${COMPONENT})(?:-nightly\\.(?:[0-9]{8}\\.)?${COMPONENT})?$`, "u");

export function hostReleaseChannel(version: string): "stable" | "nightly" | null {
  if (!RELEASE_TAG.test(version) || !parseSemver(version.slice("goat2-v".length))) return null;
  return version.includes("-nightly.") ? "nightly" : "stable";
}

/** A mismatched dev stamp (including a commit hash) does not establish an upgrade direction. */
export function canReplaceHost(current: string, bundled: string | null | undefined): boolean {
  if (!current || !bundled) return false;
  if (current === bundled) return true;
  const channel = hostReleaseChannel(current);
  if (channel === null || hostReleaseChannel(bundled) !== channel) return false;
  // Rust release_order gives the historical nightly.N train a day of zero.
  const comparable = (tag: string) => tag.slice("goat2-v".length).replace(/-nightly\.(\d+)$/u, "-nightly.0.$1");
  return compareSemverVersions(comparable(bundled), comparable(current)) > 0;
}
