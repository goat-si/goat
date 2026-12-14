import assert from "node:assert/strict";
import { mkdtemp, mkdir, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { registerLinuxTarballDesktopEntry, refreshLinuxDesktopEntries } from "./linuxDesktopEntry.ts";

for (const [exe, scheme, directory] of [
  ["goat2-desktop", "goat2", "goat2"],
  ["goat2-desktop-nightly", "goat2-nightly", "GOAT 2 Nightly $scratch %f"],
] as const) {
  test(`registers the ${scheme} wrapper with absolute paths`, async () => {
    const root = await mkdtemp(join(tmpdir(), "goat2-registration-"));
    try {
      const bundle = join(root, directory);
      const applicationsDir = join(root, "xdg", "applications");
      const entry = `${exe}.desktop`;
      const wrapper = join(bundle, `${exe}.sh`);
      await mkdir(bundle);
      await writeFile(wrapper, "", { mode: 0o755 });
      await writeFile(join(bundle, entry), [
        "[Desktop Entry]",
        "Type=Application",
        `Exec=${exe}.sh %U`,
        `TryExec=${exe}.sh`,
        "Icon=icon",
        `MimeType=x-scheme-handler/${scheme};`,
      ].join("\n"));
      const commands: string[][] = [];
      const opts = {
        execPath: join(bundle, exe),
        applicationsDir,
        execFile: async (file: string, args: readonly string[]) => { commands.push([file, ...args]); },
      };
      assert.equal(await registerLinuxTarballDesktopEntry(opts), true);
      const registered = (await readFile(join(applicationsDir, entry), "utf8")).split("\n");
      const execPath = exe === "goat2-desktop-nightly"
        ? join(root, "GOAT 2 Nightly \\\\$scratch %%f", `${exe}.sh`)
        : wrapper;
      assert.ok(registered.includes(`Exec=env -- "${execPath}" %U`));
      assert.ok(registered.includes(`TryExec=${wrapper}`));
      assert.ok(registered.includes(`Icon=${join(bundle, "icon.png")}`));
      assert.deepEqual(commands, [
        ["update-desktop-database", applicationsDir],
        ["xdg-mime", "default", entry, `x-scheme-handler/${scheme}`],
      ]);
      await registerLinuxTarballDesktopEntry(opts);
      assert.equal(commands.filter(([file]) => file === "update-desktop-database").length, 1);
      const customized = registered
        .map((line) => line.startsWith("Exec=") ? "Exec = /old/location %U" : line)
        .filter((line) => !line.startsWith("MimeType="));
      if (exe === "goat2-desktop") customized.push("MimeType = text/plain;image/png;");
      customized.push(
        "NoDisplay=true", "Name[de]=Mein GOAT", "", "[Desktop Action Custom]",
        "Name=Custom action", "Exec=/usr/bin/custom-action",
      );
      await writeFile(join(applicationsDir, entry), customized.join("\r\n"));
      await registerLinuxTarballDesktopEntry(opts);
      const refreshed = (await readFile(join(applicationsDir, entry), "utf8")).replaceAll("\r\n", "\n");
      assert.match(refreshed, /NoDisplay=true\nName\[de\]=Mein GOAT/u);
      assert.match(refreshed, /\[Desktop Action Custom\]\nName=Custom action\nExec=\/usr\/bin\/custom-action/u);
      assert.equal(refreshed.split("\n").find((line) => line.startsWith("Exec=")), registered.find((line) => line.startsWith("Exec=")));
      const expectedMime = exe === "goat2-desktop" ? "text/plain;image/png;" : "";
      assert.ok(refreshed.split("\n").includes(`MimeType=${expectedMime}x-scheme-handler/${scheme};`));
    } finally {
      await rm(root, { recursive: true, force: true });
    }
  });
}

test("a Nightly update leaves the Stable launcher alone", async () => {
  const root = await mkdtemp(join(tmpdir(), "goat2-desktop-entry-"));
  try {
    const stable = join(root, "goat2-desktop.desktop");
    const original = "[Desktop Entry]\nExec=/stable %U\nMimeType=x-scheme-handler/goat2;";
    await writeFile(stable, original);
    const nightly = join(root, "goat2-desktop-nightly.desktop");
    await writeFile(nightly, original.replace("goat2;", "goat2-nightly;"));
    await refreshLinuxDesktopEntries({ applicationsDir: root, execPath: "/nightly/GOAT 2 %f.AppImage", scheme: "goat2-nightly", execFile: async () => {} });
    assert.equal(await readFile(stable, "utf8"), original);
    assert.ok((await readFile(nightly, "utf8")).includes('Exec=env -- "/nightly/GOAT 2 %%f.AppImage" %U'));
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});
