import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtemp, rm, symlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { it } from "node:test";
import { buildLinuxDesktopEntry, buildLinuxDesktopWrapper } from "./package-platform-release.ts";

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
    await writeFile(join(dir, "chrome-sandbox"), "", { mode: 0o755 });
    const args = ["path with spaces", "--", ""];
    for (const [helperMode, probeStatus, fallback] of [
      ["1000:4755", 1, true],
      ["0:755", 1, true],
      ["0:4755", 1, false],
      ["1000:755", 0, false],
    ] as const) {
      const run = spawnSync(join(dir, "launch"), args, {
        env: { PATH: dir + ":/usr/bin:/bin", PROBE_STATUS: String(probeStatus), HELPER_MODE: helperMode },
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
