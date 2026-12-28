import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync } from "node:fs";
import { mkdtemp, readFile, rm, symlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { it } from "node:test";
import { packDirectoryToAsar } from "../../apps/desktop/scripts/pack-app-asar.ts";
import { PRESERVED_EXTRA_CA_CERTS_ENV, resolvePreservedLinuxExtraCaCerts } from "../../apps/desktop/src/app/linuxSandboxProbe.ts";
import { buildLinuxDesktopEntry, buildLinuxDesktopWrapper, packagePlatformRelease } from "./package-platform-release.ts";
import { releaseTarInputs, seedCrossPlatformRepo, TEST_BUILD_VERSION } from "./release-test-fixtures.ts";

it("preserves the sandbox when available and warns once when both mechanisms are unavailable", { skip: process.platform !== "linux" }, async () => {
  const dir = await mkdtemp(join(tmpdir(), "goat2 launcher "));
  try {
    const script = async (name: string, body: string) =>
      writeFile(join(dir, name), "#!/bin/sh\n" + body + "\n", { mode: 0o755 });
    await writeFile(join(dir, "goat2-desktop.sh"), buildLinuxDesktopWrapper("goat2-desktop"), { mode: 0o755 });
    await symlink("goat2-desktop.sh", join(dir, "launch"));
    await script("goat2-desktop", 'printf "%s\\n" "$@"; exit 17');
    await script("unshare", 'test "$*" = "--user --map-root-user /bin/true" && exit "$PROBE_STATUS"; exit 2');
    await script("stat", 'printf "%s\\n" "$HELPER_MODE"');
    await script("findmnt", 'printf "%s\\n" "$MOUNT_OPTIONS"');
    await writeFile(join(dir, "chrome-sandbox"), "", { mode: 0o755 });
    const args = ["path with spaces", "--", ""];
    for (const [helperMode, probeStatus, fallback, mountOptions] of [
      ["1000:4755", 1, true, "rw,relatime"],
      ["0:755", 1, true, "rw,relatime"],
      ["0:4755", 1, false, "rw,relatime"],
      ["1000:755", 0, false, "rw,relatime"],
      // A nosuid mount ignores the setuid bit: Chromium would find the helper, run it and abort.
      ["0:4755", 1, true, "rw,nosuid,nodev"],
      ["0:4755", 0, false, "rw,nosuid,nodev"],
      ["0:4755", 1, false, ""],
    ] as const) {
      const run = spawnSync(join(dir, "launch"), args, {
        env: { PATH: dir + ":/usr/bin:/bin", PROBE_STATUS: String(probeStatus), HELPER_MODE: helperMode, MOUNT_OPTIONS: mountOptions },
        encoding: "utf8",
      });
      assert.equal(run.status, 17, run.stderr);
      assert.equal(run.stdout, [...(fallback ? ["--no-sandbox"] : []), ...args].join("\n") + "\n");
      if (fallback) assert.match(run.stderr, /^[^\n]*--no-sandbox[^\n]*\n$/u);
      else assert.equal(run.stderr, "");
    }
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

it("aligns Linux .desktop StartupWMClass, MimeType, and notification metadata per channel", () => {
  const nightly = buildLinuxDesktopEntry({
    appName: "GOAT 2 (Nightly)",
    exeName: "goat2-desktop-nightly",
    channel: "nightly",
  });
  assert.match(nightly, /^StartupWMClass=GOAT 2 Nightly$/m);
  assert.match(nightly, /^MimeType=x-scheme-handler\/goat2-nightly;$/m);
  assert.match(nightly, /^X-GNOME-UsesNotifications=true$/m);

  const stable = buildLinuxDesktopEntry({
    appName: "GOAT 2",
    exeName: "goat2-desktop",
    channel: "stable",
  });
  assert.match(stable, /^StartupWMClass=GOAT 2$/m);
  assert.match(stable, /^MimeType=x-scheme-handler\/goat2;$/m);
  assert.match(stable, /^X-GNOME-UsesNotifications=true$/m);
});

// Electron removes NODE_EXTRA_CA_CERTS before main.ts runs (the node-options fuse), so the launcher saves it under a name
// DesktopShellEnvironment.ts reads back.
it("saves NODE_EXTRA_CA_CERTS for the app under the name the app reads", { skip: process.platform !== "linux" }, async () => {
  const dir = await mkdtemp(join(tmpdir(), "goat2-launcher-ca-"));
  try {
    const wrapper = join(dir, "goat2-desktop.sh");
    await writeFile(wrapper, buildLinuxDesktopWrapper("goat2-desktop"), { mode: 0o755 });
    await writeFile(join(dir, "goat2-desktop"), `#!/bin/sh\nprintf '%s' "\${${PRESERVED_EXTRA_CA_CERTS_ENV}-unset}"\n`, { mode: 0o755 });
    await writeFile(join(dir, "unshare"), "#!/bin/sh\nexit 0\n", { mode: 0o755 });
    const savedFor = (extra: Record<string, string>): string => {
      const run = spawnSync(wrapper, [], { env: { PATH: dir + ":/usr/bin:/bin", ...extra }, encoding: "utf8" });
      assert.equal(run.status, 0, run.stderr);
      assert.equal(run.stderr, "");
      return run.stdout;
    };
    const ca = "/etc/corp certs/$ca \"root\".pem";
    const saved = savedFor({ NODE_EXTRA_CA_CERTS: ca });
    assert.equal(saved, ca);
    assert.equal(resolvePreservedLinuxExtraCaCerts({ [PRESERVED_EXTRA_CA_CERTS_ENV]: saved }), ca);
    assert.equal(savedFor({}), "unset");
    assert.equal(savedFor({ NODE_EXTRA_CA_CERTS: "" }), "unset");
    // A path set for this launch wins over one saved by an earlier launch.
    assert.equal(savedFor({ NODE_EXTRA_CA_CERTS: ca, [PRESERVED_EXTRA_CA_CERTS_ENV]: "/old.pem" }), ca);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

it("names missing loader libraries before attempting to launch Electron", { skip: process.platform !== "linux" }, async () => {
  const dir = await mkdtemp(join(tmpdir(), "goat2-missing-libs-"));
  try {
    const wrapper = join(dir, "goat2-desktop.sh");
    await writeFile(wrapper, buildLinuxDesktopWrapper("goat2-desktop"), { mode: 0o755 });
    await writeFile(join(dir, "goat2-desktop"), "#!/bin/sh\nexit 17\n", { mode: 0o755 });
    await writeFile(join(dir, "ldd"), "#!/bin/sh\necho 'libglib-2.0.so.0 => not found'\n", { mode: 0o755 });
    const result = spawnSync(wrapper, [], {
      env: { PATH: dir + ":/usr/bin:/bin" },
      encoding: "utf8",
    });
    assert.equal(result.status, 127, result.stderr);
    assert.match(result.stderr, /libglib-2\.0\.so\.0/u);
    assert.match(result.stderr, /RELEASE\.md#start-the-linux-desktop/u);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

for (const { channel, version, iconDir } of [
  { channel: "nightly", version: "0.2.0-nightly.20261203.1", iconDir: "assets/goat2/nightly" },
  { channel: "stable", version: "0.2.0", iconDir: "assets/goat2" },
] as const) {
  it(channel + ": the Linux launcher and the app window use the icon of the channel", async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-linux-icon-"));
    // Not this machine's architecture: the packager would run the stand-in goat2-host.
    const arch = process.arch === "x64" ? "arm64" : "x64";
    try {
      const { repoRoot, binDir, electronDist, pubKeyFile, serverRuntimeDir } = await seedCrossPlatformRepo(work, "linux", arch);
      const icons = new Map<string, Buffer>();
      await packagePlatformRelease({
        platform: "linux", arch, channel, version, sha: "a1b2c3d4e5f60718293a4b5c6d7e8f9012345678", binDir, outputDir: join(work, "out"),
        publicKeyFile: pubKeyFile, repoRoot, electronDist, serverRuntimeDir, buildVersion: TEST_BUILD_VERSION,
      }, async (program, args) => {
        if (program === process.execPath && args[0]?.endsWith("pack-app-asar.ts")) {
          icons.set("window", await readFile(join(args[1] ?? "", "icon.png")));
          packDirectoryToAsar(args[1] ?? "", args[2] ?? "");
        } else if (program === "gzip") return { exitCode: 0, stdout: "--rsyncable", stderr: "" };
        else if (program === "tar" && args[0] === "-cf") {
          const { parent, stem } = releaseTarInputs(args);
          const launcher = join(parent, stem, "icon.png");
          if (existsSync(launcher)) icons.set("launcher", await readFile(launcher));
          await writeFile(args[1] ?? "", "fake-tar");
        }
        return { exitCode: 0, stdout: "", stderr: "" };
      });
      const expected = await readFile(new URL("../../" + iconDir + "/goat2-512.png", import.meta.url));
      for (const place of ["window", "launcher"]) assert.ok(icons.get(place)?.equals(expected), place + " icon");
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  });
}
