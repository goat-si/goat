// GOAT 2 desktop build channels (owner 2026-12-03): the Dev app and a Nightly app that run side by side.
// The channel is chosen when the app is packaged (scripts/build-dev-app.sh --channel), stamped into
// build-info.json inside app.asar, so a person never sets an environment variable to pick it. A missing
// or unknown stamp (an unpackaged run, an older bundle) is Dev, so the Dev app behaves exactly as before.
import { join, resolve } from "node:path";

export type DesktopBuildChannel = "dev" | "nightly";

/** The Pen channel goat2-host picks for a data folder (crates/goat2-host/src/pen_service.rs pen_channel). */
export type PenChannelName = "dev" | "release";

export interface DesktopChannelIdentity {
  readonly channel: DesktopBuildChannel;
  /** Shown in the menu, About, the tray and the title bar. */
  readonly displayName: string;
  /**
   * app.setName: no parentheses (v1 DesktopAppIdentity.configure), because Electron keeps them in its
   * User-Agent token, which breaks Turnstile in browser sessions.
   */
  readonly runtimeAppName: string;
  /** CFBundleIdentifier of the packaged app. */
  readonly bundleId: string;
  /** The renderer is served from <scheme>://app/ (also the app's own deep-link scheme). */
  readonly scheme: string;
  /** Default data folder under the home folder; GOAT2_DATA_DIR still overrides it. */
  readonly dataDirName: string;
  /** Default host port; GOAT2_HOST_PORT still overrides it. */
  readonly hostPort: number;
  /** CFBundleIdentifier of the embedded computer use helper (scripts/build-computer-use-helper.sh). */
  readonly computerUseHelperBundleId: string;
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
  },
  nightly: {
    channel: "nightly",
    displayName: "GOAT 2 (Nightly)",
    runtimeAppName: "GOAT 2 Nightly",
    bundleId: "si.goat.goat2.nightly",
    scheme: "goat2-nightly",
    // ~/.goat2 is the release data folder: the host then uses the Release Pen channel and the existing
    // ~/.goat2/pen node, which the TestFlight phone app pairs with (scripts/mobile-testflight.ts).
    dataDirName: ".goat2",
    hostPort: 3874,
    computerUseHelperBundleId: "si.goat.goat2.nightly.computer-use",
  },
};

export const DESKTOP_BUILD_CHANNELS: readonly DesktopBuildChannel[] = ["dev", "nightly"];

/** The stamped channel, or Dev for anything missing or unknown. */
export function resolveDesktopBuildChannel(stamp: unknown): DesktopBuildChannel {
  return stamp === "nightly" ? "nightly" : "dev";
}

export function desktopChannelIdentity(channel: DesktopBuildChannel): DesktopChannelIdentity {
  return IDENTITIES[channel];
}

/** Absolute data folder: GOAT2_DATA_DIR when set, else ~/<channel data folder>. */
export function resolveDesktopDataDir(
  identity: DesktopChannelIdentity,
  env: Readonly<Record<string, string | undefined>>,
  homeDir: string,
): string {
  // Same rule as before channels existed: only an unset variable falls back to the default.
  return resolve(env.GOAT2_DATA_DIR ?? join(homeDir, identity.dataDirName));
}

/** Host port: GOAT2_HOST_PORT when set, else the channel's port. */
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
