import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { it } from "node:test";
import * as rt from "./release-types.ts";
import { buildLinuxDeb } from "./linux-deb.ts";

it("builds channel-specific Debian packages with a root-owned sandbox and desktop launcher", { skip: process.platform !== "linux" }, async () => {
  const dir = await mkdtemp(join(tmpdir(), "goat2-deb-test-"));
  try {
    for (const channel of ["nightly", "stable"] as const) {
      const arch = channel === "nightly" ? "arm64" : "x64";
      const version = channel === "nightly" ? "1.2.3-nightly.20261205.2" : "1.2.3";
      const name = channel === "nightly" ? "goat2-desktop-nightly" : "goat2-desktop";
      const stage = join(dir, channel);
      const appDir = join(stage, "app");
      await mkdir(appDir, { recursive: true });
      await writeFile(join(appDir, "chrome-sandbox"), "sandbox", { mode: 0o755 });
      await writeFile(join(appDir, name), "electron", { mode: 0o755 });
      await writeFile(join(appDir, "icon.png"), "icon");
      await mkdir(join(appDir, "resources"), { recursive: true, mode: 0o777 });
      await writeFile(join(appDir, "resources/release-public-key.pem"), "key", { mode: 0o666 });
      const helperPath = join(stage, "helper");
      await writeFile(helperPath, "installer", { mode: 0o755 });
      const debPath = join(dir, rt.linuxDebFileName(channel, version, "0123456789ab", arch));
      await buildLinuxDeb({ appDir, root: join(stage, "pkg"), channel, arch, version, debPath, helperPath }, rt.defaultCommandRunner);
      const field = (key: string) => execFileSync("dpkg-deb", ["-f", debPath, key], { encoding: "utf8" }).trim();
      assert.equal(field("Package"), name);
      assert.equal(field("Architecture"), arch === "arm64" ? "arm64" : "amd64");
      assert.equal(field("Version"), version.replace("-nightly", "~nightly"));
      const listing = execFileSync("dpkg-deb", ["-c", debPath], { encoding: "utf8" });
      assert.match(listing, new RegExp(`^-rwsr-xr-x root/root .*\\./opt/${name}/chrome-sandbox$`, "m"));
      assert.match(listing, /^-rw-r--r-- root\/root .*\/resources\/release-public-key.pem$/mu);
      const extract = join(stage, "extract");
      execFileSync("dpkg-deb", ["-x", debPath, extract]);
      const desktop = await readFile(join(extract, "usr/share/applications", name + ".desktop"), "utf8");
      assert.ok(desktop.includes(`Exec=/opt/${name}/${name} %U`));
      assert.equal(await readFile(join(extract, "opt", name, "install-update"), "utf8"), "installer");
    }
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});
