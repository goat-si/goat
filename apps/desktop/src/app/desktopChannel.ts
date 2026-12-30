// The packager sets the channel in build-info.json so installed channels can run side by side.
import { join, resolve } from "node:path";

export const GOAT2_RELEASES_REPOSITORY = "goat-si/goat2-releases";
export const GOAT2_DESKTOP_UPDATE_FEED_BASE_URL = `https://raw.githubusercontent.com/${GOAT2_RELEASES_REPOSITORY}/main/feeds`;

export type DesktopBuildChannel = "dev" | "nightly" | "stable";

export type PenChannelName = "dev" | "release";

export interface DesktopChannelIdentity {
  readonly channel: DesktopBuildChannel;
  readonly displayName: string;
  // Electron includes app.setName in the User-Agent, where parentheses break Turnstile.
  readonly runtimeAppName: string;
  readonly bundleId: string;
  /** The renderer is served from <scheme>://app/ (also the app's own deep-link scheme). */
  readonly scheme: string;
  readonly dataDirName: string;
  readonly hostPort: number;
  readonly computerUseHelperBundleId: string;
  readonly updateFeedBaseUrl: string | null;
}

const IDENTITIES: Readonly<Record<DesktopBuildChannel, DesktopChannelIdentity>> = {
  dev: {
    channel: "dev",
    displayName: "GOAT 2 (Dev)",
    runtimeAppName: "GOAT 2 Dev",
    bundleId: "si.goat.goat2.dev",
    scheme: "goat2-dev",
    dataDirName: ".goat2-dev",
    hostPort: 3873,
    computerUseHelperBundleId: "si.goat.goat2.dev.computer-use",
    updateFeedBaseUrl: null,
  },
  nightly: {
    channel: "nightly",
    displayName: "GOAT 2 (Nightly)",
    runtimeAppName: "GOAT 2 Nightly",
    bundleId: "si.goat.goat2.nightly",
    scheme: "goat2-nightly",
    // Nightly keeps the existing Release Pen node used for TestFlight pairing.
    dataDirName: ".goat2",
    hostPort: 3874,
    computerUseHelperBundleId: "si.goat.goat2.nightly.computer-use",
    updateFeedBaseUrl: GOAT2_DESKTOP_UPDATE_FEED_BASE_URL,
  },
  stable: {
    channel: "stable",
    displayName: "GOAT 2",
    runtimeAppName: "GOAT 2",
    bundleId: "si.goat.goat2",
    scheme: "goat2",
    dataDirName: ".goat2-release",
    hostPort: 3875,
    computerUseHelperBundleId: "si.goat.goat2.computer-use",
    updateFeedBaseUrl: GOAT2_DESKTOP_UPDATE_FEED_BASE_URL,
  },
};

export const DESKTOP_BUILD_CHANNELS: readonly DesktopBuildChannel[] = ["dev", "nightly", "stable"];

export function resolveDesktopBuildChannel(stamp: unknown): DesktopBuildChannel {
  if (stamp === "stable") return "stable";
  if (stamp === "nightly") return "nightly";
  return "dev";
}

export function desktopChannelIdentity(channel: DesktopBuildChannel): DesktopChannelIdentity {
  return IDENTITIES[channel];
}

/** Windows tools can redirect HOME independently of the user's profile. */
export function desktopHome(
  env: Readonly<Record<string, string | undefined>>,
  fallback: string,
  platform: NodeJS.Platform = process.platform,
): string {
  if (platform !== "win32") return fallback;
  return env.USERPROFILE || (env.HOMEDRIVE && env.HOMEPATH && env.HOMEDRIVE + env.HOMEPATH) || env.HOME || fallback;
}

/** Both overrides name the data folder itself, independent of the build channel. */
export function resolveDesktopDataDir(
  identity: DesktopChannelIdentity,
  env: Readonly<Record<string, string | undefined>>,
  homeDir: string,
): string {
  return resolve(env.GOAT2_DATA_DIR || env.GOAT2_HOME || join(desktopHome(env, homeDir), identity.dataDirName));
}

export function resolveDesktopHostPort(
  identity: DesktopChannelIdentity,
  env: Readonly<Record<string, string | undefined>>,
): number {
  return Number(env.GOAT2_HOST_PORT ?? identity.hostPort);
}

/** Mirrors goat2-host pen_channel: exactly a folder named .goat2-dev is Dev, any other name Release. */
export function penChannelForDataDir(dataDir: string): PenChannelName {
  const name = resolve(dataDir).split(/[\\/]/).pop();
  return name === ".goat2-dev" ? "dev" : "release";
}

/** Bench mode must exclude every channel under both OS homes and the profile selected at startup. */
export function defaultDataDirs(env: NodeJS.ProcessEnv, osHome: string, accountHome: string): string[] {
  const homes = new Set([osHome, accountHome, desktopHome(env, osHome)]);
  return [...homes].flatMap((home) => DESKTOP_BUILD_CHANNELS.map((c) => resolveDesktopDataDir(desktopChannelIdentity(c), {}, home)));
}
