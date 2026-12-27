import { mkdtempSync, rmSync } from "node:fs";
import { mkdir, symlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { GOAT2_APPLE_TEAM_ID, GOAT2_ASIDE_ACP_BINARY, GOAT2_CLI_BINARIES, GOAT2_PEN_BINARIES, GOAT2_SANDBOX_BINARY, cliArchiveStem, expectedCuHelperBundleId, expectedDesktopBundleId } from "./release-types.ts";
import type { CommandResult, CommandRunner } from "./release-types.ts";
import { buildMinimalMachOBuffer } from "./verify-binary-format.ts";
import { macAsarIntegrityPlistEntry, stageMacAppFuseFixture } from "./desktop-fuses.ts";
import { SERVER_ONLY_KEY_PEM, seedWindowsStagedApp } from "./verify-platform-test-fixtures.ts";
import { seedServerPieces } from "./release-test-fixtures.ts";

export const MAC_ASAR_HASH = ((): string => {
  const dir = mkdtempSync(join(tmpdir(), "goat2-mac-asar-hash-"));
  try {
    return stageMacAppFuseFixture(join(dir, "probe.app"), buildMinimalMachOBuffer("arm64"));
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
})();

export function makeValidInfoPlistXml(
  version: string,
  sha: string,
  bundleId: string,
  extra = "",
  asarHash = MAC_ASAR_HASH,
): string {
  return `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key>
  <string>${bundleId}</string>
  <key>LSMinimumSystemVersion</key>
  <string>13.5</string>
  <key>CFBundleShortVersionString</key>
  <string>${version}</string>
  <key>GOAT2Commit</key>
  <string>${sha}</string>
  <key>GOAT2Dirty</key>
  <false/>
  <key>NSMicrophoneUsageDescription</key>
  <string>GOAT 2 uses this Mac&apos;s microphone for voice input.</string>
  <key>NSCameraUsageDescription</key>
  <string>Shows the screen of an iPhone or iPad connected by USB.</string>
  <key>NSAppleEventsUsageDescription</key><string>Commands may need to control other apps.</string>
  ${macAsarIntegrityPlistEntry(asarHash)}
  ${extra}
</dict>
</plist>`;
}

function makeHelperInfoPlistXml(bundleId: string, extraKeys = ""): string {
  return `<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict><key>CFBundleIdentifier</key><string>${bundleId}</string>${extraKeys}</dict></plist>`;
}

export const VALID_ENTITLEMENTS_XML = `<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<dict>
  <key>com.apple.security.cs.allow-jit</key><true/>
  <key>com.apple.security.device.audio-input</key><true/>
  <key>com.apple.security.device.camera</key><true/>
  <key>com.apple.security.automation.apple-events</key><true/>
</dict>
</plist>`;

interface MockVerifyConfig {
  readonly version: string;
  readonly channel: "nightly" | "stable";
  readonly sha: string;
  readonly shortSha: string;
  readonly infoPlistXml?: string;
  readonly helperBundleId?: string;
  readonly entitlementsXml?: string;
  readonly addDsymInApp?: boolean;
  readonly zipEntries?: readonly string[];
  readonly zipSymlinkEscape?: boolean;
  readonly tarVerboseLines?: readonly string[];
  readonly tarNameLines?: readonly string[];
  readonly spctlExecStdout?: string;
  readonly helperTeam?: string;
  readonly cliBadAuthority?: boolean;
  readonly cliFailVerify?: boolean;
  readonly manifestCommit?: string;
  readonly machOArch?: "arm64" | "x64" | "universal";
  readonly dmgPubKeyPem?: string;
  readonly zipPubKeyPem?: string;
  readonly omitAppPen?: boolean;
  readonly macFuseWire?: string;
}

async function seedMockAppTree(
  rootDir: string,
  addDsym: boolean,
  machOArch: "arm64" | "x64" | "universal",
  pubKeyPem?: string,
  omitPen = false,
  fuseWire?: string,
): Promise<void> {
  const appDir = join(rootDir, "GOAT 2 (Nightly).app");
  await mkdir(join(appDir, "Contents", "Resources", "bin"), { recursive: true });
  await mkdir(join(appDir, "Contents", "Helpers", "GOAT 2 Computer Use (Nightly).app", "Contents"), {
    recursive: true,
  });
  await writeFile(join(appDir, "Contents", "Info.plist"), "plist");
  await mkdir(join(appDir, "Contents", "Frameworks", "GOAT 2 (Nightly) Host.app", "Contents"), { recursive: true });
  await writeFile(
    join(appDir, "Contents", "Helpers", "GOAT 2 Computer Use (Nightly).app", "Contents", "Info.plist"),
    "helper-plist",
  );
  const machBuf = buildMinimalMachOBuffer(machOArch);
  stageMacAppFuseFixture(appDir, machBuf, fuseWire);
  for (const bin of [...GOAT2_CLI_BINARIES, "hc", ...(omitPen ? [] : [...GOAT2_PEN_BINARIES, GOAT2_SANDBOX_BINARY, GOAT2_ASIDE_ACP_BINARY])]) {
    await writeFile(join(appDir, "Contents", "Resources", "bin", bin), machBuf);
  }
  if (pubKeyPem !== undefined) {
    await writeFile(join(appDir, "Contents", "Resources", "release-public-key.pem"), pubKeyPem, "utf8");
  }
  if (addDsym) {
    await mkdir(join(appDir, "Contents", "Resources", "bin", "goat2-host.dSYM"), { recursive: true });
  }
}

export function createMockVerifyRunner(
  cfg: MockVerifyConfig,
  state: { detached: boolean; attached: boolean; executedCliSmoke: boolean },
): CommandRunner {
  const cliStem = cliArchiveStem("darwin", "arm64");
  const expectedAppId = expectedDesktopBundleId(cfg.channel);
  const expectedHelperId = cfg.helperBundleId ?? expectedCuHelperBundleId(cfg.channel);
  const machArch = cfg.machOArch ?? "arm64";

  return async (program, args): Promise<CommandResult> => {
    if (program === "hdiutil" && args[0] === "attach") {
      const mp = args[args.indexOf("-mountpoint") + 1] ?? "";
      await seedMockAppTree(mp, Boolean(cfg.addDsymInApp), machArch, cfg.dmgPubKeyPem, Boolean(cfg.omitAppPen), cfg.macFuseWire);
      state.attached = true;
      return { exitCode: 0, stdout: "", stderr: "" };
    }
    if (program === "hdiutil" && args[0] === "detach") {
      state.detached = true;
      return { exitCode: 0, stdout: "", stderr: "" };
    }
    if (program === "ditto" && args[0] === "-x") {
      const dest = args[3] ?? "";
      await seedMockAppTree(dest, false, machArch, cfg.zipPubKeyPem ?? cfg.dmgPubKeyPem, Boolean(cfg.omitAppPen), cfg.macFuseWire);
      if (cfg.zipSymlinkEscape) {
        await symlink("/etc/passwd", join(dest, "GOAT 2 (Nightly).app", "escape-link"));
      }
      return { exitCode: 0, stdout: "", stderr: "" };
    }
    if (program === "codesign" && args[0] === "--verify") {
      const target = args[args.length - 1] ?? "";
      if (cfg.cliFailVerify && target.includes(cliStem)) {
        return { exitCode: 1, stdout: "", stderr: "code object is not signed at all" };
      }
      return { exitCode: 0, stdout: "", stderr: "" };
    }
    if (program === "codesign" && args[0] === "-dvvv") {
      const target = args[1] ?? "";
      const team = target.includes("Helpers") && cfg.helperTeam !== undefined ? cfg.helperTeam : GOAT2_APPLE_TEAM_ID;
      const authority =
        cfg.cliBadAuthority && target.includes(cliStem)
          ? "Authority=Apple Development: Dev Cert"
          : `Authority=Developer ID Application: GOAT Inc. (${team})`;
      return {
        exitCode: 0,
        stdout: "",
        stderr: `CodeDirectory v=20500 flags=0x10000(runtime)\n${authority}\nTeamIdentifier=${team}\n`,
      };
    }
    if (program === "codesign" && args[0] === "-d" && args[1] === "--entitlements") {
      if (!(args.at(-1) ?? "").endsWith(".app")) return { exitCode: 0, stdout: "", stderr: "" };
      return { exitCode: 0, stdout: cfg.entitlementsXml ?? VALID_ENTITLEMENTS_XML, stderr: "" };
    }
    if (program === "plutil") {
      const plistPath = args[args.length - 1] ?? "";
      if (plistPath.includes("Host.app")) return { exitCode: 0, stdout: makeHelperInfoPlistXml(`${expectedAppId}.host`, "<key>LSBackgroundOnly</key><true/>"), stderr: "" };
      if (plistPath.includes("Helpers")) {
        return { exitCode: 0, stdout: makeHelperInfoPlistXml(expectedHelperId), stderr: "" };
      }
      return {
        exitCode: 0,
        stdout: cfg.infoPlistXml ?? makeValidInfoPlistXml(cfg.version, cfg.sha, expectedAppId),
        stderr: "",
      };
    }
    if (program === "spctl" && args.includes("exec")) {
      return {
        exitCode: 0,
        stdout: "",
        stderr:
          cfg.spctlExecStdout ??
          "GOAT 2 (Nightly).app: accepted\nsource=Notarized Developer ID\norigin=Developer ID Application: GOAT Inc. (U9ATA49N28)\n",
      };
    }
    if (program === "unzip" && args[0] === "-Z1") {
      const entries = cfg.zipEntries ?? [
        "GOAT 2 (Nightly).app/",
        "GOAT 2 (Nightly).app/Contents/Info.plist",
        "GOAT 2 (Nightly).app/Contents/Resources/bin/goat2-host",
      ];
      return { exitCode: 0, stdout: `${entries.join("\n")}\n`, stderr: "" };
    }
    if (program === "tar" && args[0] === "-tvzf") {
      const lines = cfg.tarVerboseLines ?? [
        `drwxr-xr-x 0/0 0 Dec 3 00:00 ${cliStem}/`,
        ...GOAT2_CLI_BINARIES.map((b) => `-rwxr-xr-x 0/0 100 Dec 3 00:00 ${cliStem}/${b}`),
        `-rw-r--r-- 0/0 20 Dec 3 00:00 ${cliStem}/LICENSE`,
        `-rw-r--r-- 0/0 20 Dec 3 00:00 ${cliStem}/NOTICE`,
        `-rw-r--r-- 0/0 200 Dec 3 00:00 ${cliStem}/runtime-manifest.json`,
      ];
      return { exitCode: 0, stdout: `${lines.join("\n")}\n`, stderr: "" };
    }
    if (program === "tar" && args[0] === "-tzf") {
      const lines = cfg.tarNameLines ?? [
        `${cliStem}/`,
        ...GOAT2_CLI_BINARIES.map((b) => `${cliStem}/${b}`),
        `${cliStem}/LICENSE`,
        `${cliStem}/NOTICE`,
        `${cliStem}/runtime-manifest.json`,
      ];
      return { exitCode: 0, stdout: `${lines.join("\n")}\n`, stderr: "" };
    }
    if (program.endsWith("/node/bin/node") && args[0] === "--version") {
      return { exitCode: 0, stdout: "goat2-screen-cell 1.0.0\n", stderr: "" };
    }
    if (program.endsWith("/hc") && args[0] === "--version") {
      return { exitCode: 0, stdout: "herdr-core 0.1.23\n", stderr: "" };
    }
    if ((program.endsWith("/goat2-pen") || program.endsWith("/goat2-pen-rust")) && args[0] === "version") return { exitCode: 0, stdout: `pen ${cfg.version}\n`, stderr: "" };
    if (program === "tar" && args[0] === "-xzf") {
      const dest = args[args.indexOf("-C") + 1] ?? "";
      const rootDir = join(dest, cliStem);
      await mkdir(rootDir, { recursive: true });
      const machBuf = buildMinimalMachOBuffer(machArch);
      for (const bin of GOAT2_CLI_BINARIES) await writeFile(join(rootDir, bin), machBuf, { mode: 0o755 });
      await writeFile(join(rootDir, "LICENSE"), "MIT\n");
      await writeFile(join(rootDir, "NOTICE"), "Notice\n");
      await writeFile(
        join(rootDir, "runtime-manifest.json"),
        JSON.stringify({
          schemaVersion: 1,
          version: cfg.version,
          channel: cfg.channel,
          commit: cfg.manifestCommit ?? cfg.sha,
          platform: "darwin",
          arch: "arm64",
          binaries: [...GOAT2_CLI_BINARIES, "goat2-pen", "goat2-pen-rust", GOAT2_SANDBOX_BINARY, GOAT2_ASIDE_ACP_BINARY],
        }),
      );
      await seedServerPieces(rootDir, "darwin", "arm64", machBuf, cfg.dmgPubKeyPem ?? SERVER_ONLY_KEY_PEM);
      return { exitCode: 0, stdout: "", stderr: "" };
    }
    if (program.endsWith("/goat2") || program.endsWith("/goat2-host")) {
      state.executedCliSmoke = true;
      if (program.endsWith("/goat2-host") && args[0] === "version") {
        return { exitCode: 0, stdout: `${JSON.stringify({ version: `0.0.0+${cfg.shortSha}` })}\n`, stderr: "" };
      }
      return { exitCode: 0, stdout: "ok", stderr: "" };
    }
    return { exitCode: 0, stdout: "ok", stderr: "" };
  };
}

// The server archive's release key when a test gives the desktop bundle none.
