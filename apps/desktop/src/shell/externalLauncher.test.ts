import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { editorScanFs } from "./editorScanFs.ts";
import {
  createExternalLauncher,
  EDITORS,
  formatTargetWithPosition,
  isPrereleaseZedPath,
  isVersionedBundle,
  parseTargetPathAndPosition,
  resolveAvailableEditors,
  resolveCommandEditorArgs,
  resolveFileManagerRevealKind,
  resolveWindowsCmdShimLaunch,
  sanitizeExternalLaunchEnv,
  validateAbsoluteLocalPath,
  type LauncherFs,
  type SpawnDetachedRequest,
} from "./externalLauncher.ts";

interface FakeFsSpec {
  readonly files?: readonly string[];
  readonly dirs?: readonly string[];
  readonly nonExecutableFiles?: readonly string[];
  readonly realpaths?: Readonly<Record<string, string>>;
}

function makeFakeFs(spec: FakeFsSpec): LauncherFs {
  const files = new Set(spec.files ?? []);
  const nonExec = new Set(spec.nonExecutableFiles ?? []);
  const dirs = new Set(spec.dirs ?? []);
  const realpaths = spec.realpaths ?? {};

  return {
    async stat(filePath) {
      if (files.has(filePath) || nonExec.has(filePath)) {
        return { isFile: () => true, isDirectory: () => false };
      }
      if (dirs.has(filePath)) {
        return { isFile: () => false, isDirectory: () => true };
      }
      throw Object.assign(new Error(`ENOENT: ${filePath}`), { code: "ENOENT" });
    },
    async accessExecutable(filePath) {
      return files.has(filePath);
    },
    async readdir(dirPath) {
      const normalized = dirPath.endsWith("/") || dirPath.endsWith("\\") ? dirPath.slice(0, -1) : dirPath;
      const entries = new Set<string>();
      for (const candidate of [...files, ...nonExec, ...dirs]) {
        if (!candidate.startsWith(`${normalized}/`) && !candidate.startsWith(`${normalized}\\`)) continue;
        const rest = candidate.slice(normalized.length + 1);
        const first = rest.split(/[\\/]/)[0];
        if (first) entries.add(first);
      }
      return [...entries];
    },
    async realpath(filePath) {
      if (filePath in realpaths) return realpaths[filePath]!;
      if (files.has(filePath) || nonExec.has(filePath) || dirs.has(filePath)) return filePath;
      throw Object.assign(new Error(`ENOENT: ${filePath}`), { code: "ENOENT" });
    },
  };
}

const editorOf = (id: (typeof EDITORS)[number]["id"]) => {
  const found = EDITORS.find((e) => e.id === id);
  assert.ok(found, `missing editor ${id}`);
  return found;
};

describe("externalLauncher helpers", () => {
  it("parses and formats target paths with line and column", () => {
    assert.deepEqual(parseTargetPathAndPosition("/repo/a.ts:42:7"), {
      path: "/repo/a.ts",
      line: "42",
      column: "7",
    });
    assert.deepEqual(parseTargetPathAndPosition("/repo/a.ts:42"), {
      path: "/repo/a.ts",
      line: "42",
      column: undefined,
    });
    assert.equal(parseTargetPathAndPosition("/repo/a.ts"), null);

    assert.equal(formatTargetWithPosition("/repo/a.ts", 12, 3), "/repo/a.ts:12:3");
    assert.equal(formatTargetWithPosition("/repo/a.ts", 12), "/repo/a.ts:12");
    assert.equal(formatTargetWithPosition("/repo/a.ts:9:2", 12, 3), "/repo/a.ts:9:2");
    assert.throws(() => formatTargetWithPosition("   "), /non-empty/);
    assert.throws(() => formatTargetWithPosition("/repo/a.ts\0bad"), /control characters/);
    assert.throws(() => formatTargetWithPosition("/repo/a.ts\nrm -rf /"), /control characters/);
    assert.throws(() => formatTargetWithPosition("/repo/a.ts", 0), /Invalid line/);
    assert.throws(() => formatTargetWithPosition("/repo/a.ts", 1, 0), /Invalid column/);
  });

  it("builds command arguments per editor launchStyle", () => {
    assert.deepEqual(resolveCommandEditorArgs(editorOf("vscode"), "/repo/src", true, undefined), [
      "--new-window",
      "/repo/src",
    ]);
    assert.deepEqual(resolveCommandEditorArgs(editorOf("vscode"), "/repo/a.ts", false, undefined), ["/repo/a.ts"]);
    assert.deepEqual(resolveCommandEditorArgs(editorOf("cursor"), "/repo/a.ts:15:3", false, undefined), [
      "--goto",
      "/repo/a.ts:15:3",
    ]);
    assert.deepEqual(resolveCommandEditorArgs(editorOf("zed"), "/repo/a.ts:15:3", false, undefined), [
      "/repo/a.ts:15:3",
    ]);
    assert.deepEqual(resolveCommandEditorArgs(editorOf("idea"), "/repo/a.ts:15:3", false, "/repo"), [
      "/repo",
      "--line",
      "15",
      "--column",
      "2",
      "/repo/a.ts",
    ]);
    assert.deepEqual(resolveCommandEditorArgs(editorOf("idea"), "/repo/a.ts:15", false, undefined), [
      "--line",
      "15",
      "/repo/a.ts",
    ]);
  });

  it("strips ELECTRON_RUN_AS_NODE, GOAT2_* internal vars, and Node inspector variables from launch env", () => {
    const cleaned = sanitizeExternalLaunchEnv({
      PATH: "/usr/bin",
      ELECTRON_RUN_AS_NODE: "1",
      GOAT2_DEV_INSPECT: "1",
      GOAT2_APP_OWNER_ID: "owner-secret",
      GOAT2_ENGINE_HELPER_ENTRY: "/app/helper.js",
      GOAT2_FORGE_HELPER_ENTRY: "/app/forge-helper/dist/main.js",
      GOAT2_FORGE_HELPER_NODE: "/Applications/GOAT 2 (Dev).app/Contents/MacOS/GOAT 2 (Dev)",
      GOAT2_FORGE_HELPER_RUN_AS_NODE: "1",
      GOAT2_PASSKEY_BRIDGE_SOCKET: "/tmp/passkey-bridge/pk.sock",
      GOAT2_PASSKEY_BRIDGE_TOKEN: "secret-passkey-bridge-token",
      GOAT2_PASSKEY_HELPER: "/usr/local/bin/goat2-passkey-helper",
      NODE_OPTIONS: "--in\\spect=9229",
    });
    assert.equal(cleaned.PATH, "/usr/bin");
    assert.equal(cleaned.ELECTRON_RUN_AS_NODE, undefined);
    assert.equal(cleaned.GOAT2_DEV_INSPECT, undefined);
    assert.equal(cleaned.GOAT2_APP_OWNER_ID, undefined);
    assert.equal(cleaned.GOAT2_ENGINE_HELPER_ENTRY, undefined);
    assert.equal(cleaned.GOAT2_FORGE_HELPER_ENTRY, undefined);
    assert.equal(cleaned.GOAT2_FORGE_HELPER_NODE, undefined);
    assert.equal(cleaned.GOAT2_FORGE_HELPER_RUN_AS_NODE, undefined);
    assert.equal(cleaned.GOAT2_PASSKEY_BRIDGE_SOCKET, undefined);
    assert.equal(cleaned.GOAT2_PASSKEY_BRIDGE_TOKEN, undefined);
    assert.equal(cleaned.GOAT2_PASSKEY_HELPER, undefined);
    assert.equal(cleaned.NODE_OPTIONS, undefined);

    const benign = sanitizeExternalLaunchEnv({
      NODE_OPTIONS: "--max-old-space-size=4096",
    });
    assert.equal(benign.NODE_OPTIONS, "--max-old-space-size=4096");
  });

  it("enforces absolute local paths and rejects UNC, device, relative, and leading-dash paths", () => {
    assert.equal(validateAbsoluteLocalPath("/Users/jun/repo/a.ts", "darwin"), "/Users/jun/repo/a.ts");
    assert.equal(validateAbsoluteLocalPath("C:\\repo\\a.ts", "win32"), "C:\\repo\\a.ts");
    assert.equal(validateAbsoluteLocalPath("D:/repo/a.ts", "win32"), "D:/repo/a.ts");

    for (const bad of ["relative/a.ts", "//network/share/a.ts", "-flag", "--new-window", "a.ts"]) {
      assert.throws(() => validateAbsoluteLocalPath(bad, "darwin"));
    }
    for (const bad of [
      "\\\\server\\share\\a.ts",
      "//server/share/a.ts",
      "\\\\?\\C:\\repo\\a.ts",
      "\\\\.\\COM1",
      "C:relative\\a.ts",
      "-flag",
      "relative\\a.ts",
    ]) {
      assert.throws(() => validateAbsoluteLocalPath(bad, "win32"));
    }
  });

  it("wraps Windows .cmd/.bat shims via cmd.exe /d /s /c and rejects metacharacters", () => {
    const launch = resolveWindowsCmdShimLaunch(
      "C:\\Program Files\\Microsoft VS Code\\bin\\code.cmd",
      ["--goto", "C:\\repo\\src\\a.ts:10:2"],
      { ComSpec: "C:\\Windows\\System32\\cmd.exe" },
    );
    assert.equal(launch.command, "C:\\Windows\\System32\\cmd.exe");
    assert.equal(launch.windowsVerbatimArguments, true);
    assert.deepEqual(launch.args, [
      "/d",
      "/s",
      "/c",
      '""C:\\Program Files\\Microsoft VS Code\\bin\\code.cmd" "--goto" "C:\\repo\\src\\a.ts:10:2""',
    ]);

    for (const unsafe of [
      "C:\\repo\\a&calc.ts",
      "C:\\repo\\a|calc.ts",
      "C:\\repo\\a>out.ts",
      "C:\\repo\\a<in.ts",
      "C:\\repo\\a^b.ts",
      "C:\\repo\\%TEMP%\\a.ts",
      "C:\\repo\\!VAR!\\a.ts",
      'C:\\repo\\a"b.ts',
      "C:\\repo\\a\\",
    ]) {
      assert.throws(
        () => resolveWindowsCmdShimLaunch("C:\\bin\\code.cmd", [unsafe], {}),
        /unsafe characters/,
      );
    }
  });

  it("detects versioned macOS bundles and prerelease Zed paths accurately", () => {
    assert.equal(isVersionedBundle("IntelliJ IDEA 2025.1.app", "IntelliJ IDEA"), true);
    assert.equal(isVersionedBundle("Visual Studio Code - Insiders.app", "Visual Studio Code"), false);
    assert.equal(isPrereleaseZedPath("C:\\Users\\zedpreview\\AppData\\Local\\Programs\\Zed\\zed.exe"), false);
    assert.equal(isPrereleaseZedPath("C:\\Users\\jun\\AppData\\Local\\Programs\\Zed Preview\\zed.exe"), true);
  });
});

describe("externalLauncher discovery & launch", () => {
  it("shares a pending listing and retries a rejected read within the same scan", async () => {
    const pending = Promise.withResolvers<readonly string[]>();
    let reads = 0;
    const fs = editorScanFs({
      ...makeFakeFs({}),
      readdir: () => ++reads === 1 ? pending.promise : Promise.resolve(["Editor.app"]),
    });
    const first = fs.readdir("/Applications");
    const second = fs.readdir("/Applications");
    assert.equal(first, second);
    assert.equal(reads, 1);
    pending.reject(new Error("temporary failure"));
    await assert.rejects(first, /temporary failure/);
    assert.deepEqual(await fs.readdir("/Applications"), ["Editor.app"]);
    assert.equal(reads, 2);
  });

  it("shares macOS bundle listings within a scan and sees new installs on refresh", async () => {
    const fs = makeFakeFs({ files: ["/Applications/IntelliJ IDEA 2025.1.app/Contents/MacOS/idea"] });
    const list = fs.readdir;
    const reads: string[] = [];
    let installed = false;
    fs.readdir = async (dir) => {
      reads.push(dir);
      if (!installed) throw new Error("directory unavailable");
      return list(dir);
    };
    const launcher = createExternalLauncher({
      platform: "darwin", homeDirectory: "/home/test", getEnv: () => ({ PATH: "/bin" }), fs,
    });
    const first = await launcher.getAvailableEditors();
    assert.ok(!first.editors.includes("idea"));
    installed = true;
    reads.length = 0;
    const refreshed = await launcher.getAvailableEditors({ forceRefresh: true });
    assert.ok(refreshed.editors.includes("idea"));
    assert.equal(reads.filter((dir) => dir === "/Applications").length, 1);
    assert.equal(reads.filter((dir) => dir === "/home/test/Applications").length, 1);
    assert.equal(reads.length, new Set(reads).size);
  });

  it("detects macOS editors from PATH, app bundles, and guards OpenZFS zed", async () => {
    const fs = makeFakeFs({
      files: [
        "/opt/homebrew/bin/cursor",
        "/Applications/Visual Studio Code.app/Contents/Resources/app/bin/code",
        "/Applications/Visual Studio Code - Insiders.app/Contents/Resources/app/bin/code-insiders",
        "/Applications/Antigravity IDE.app/Contents/Resources/app/bin/antigravity-ide",
        "/Applications/IntelliJ IDEA 2025.1.app/Contents/MacOS/idea",
        "/usr/local/bin/zed",
      ],
      dirs: [
        "/Applications",
        "/Applications/Visual Studio Code.app",
        "/Applications/Visual Studio Code - Insiders.app",
        "/Applications/Antigravity IDE.app",
        "/Applications/IntelliJ IDEA 2025.1.app",
      ],
    });

    const snapshot = await resolveAvailableEditors({
      platform: "darwin",
      env: { PATH: "/opt/homebrew/bin:/usr/local/bin", HOME: "/Users/jun" },
      homeDirectory: "/Users/jun",
      fs,
      // Simulate OpenZFS `zed` rejecting --version.
      probeZed: async () => false,
    });

    assert.equal(snapshot.revealKind, "finder");
    assert.deepEqual(snapshot.editors, [
      "cursor",
      "vscode",
      "vscode-insiders",
      "antigravity",
      "idea",
      "file-manager",
    ]);

    // When Zed.app bundle CLI exists, Zed is detected without falling back to PATH zed.
    const fsWithZed = makeFakeFs({
      files: ["/Applications/Zed.app/Contents/MacOS/cli"],
      dirs: ["/Applications", "/Applications/Zed.app"],
    });
    const zedSnap = await resolveAvailableEditors({
      platform: "darwin",
      env: { PATH: "/usr/bin", HOME: "/Users/jun" },
      homeDirectory: "/Users/jun",
      fs: fsWithZed,
      probeZed: async () => false,
    });
    assert.deepEqual(zedSnap.editors, ["zed", "file-manager"]);
  });

  it("reports file-manager revealKind across platforms", () => {
    assert.equal(resolveFileManagerRevealKind("darwin", {}), "finder");
    assert.equal(resolveFileManagerRevealKind("win32", {}), "file-explorer");
    assert.equal(resolveFileManagerRevealKind("linux", { DISPLAY: ":0" }), "files");
    assert.equal(resolveFileManagerRevealKind("linux", {}), null);
  });

  it("spawns editors with argv array and sanitized env, and caches discovery", async () => {
    let clock = 1_000;
    let statCalls = 0;
    const spawned: SpawnDetachedRequest[] = [];
    const revealed: string[] = [];
    const opened: string[] = [];
    const baseFs = makeFakeFs({
      files: ["/usr/local/bin/cursor", "/repo/src/index.ts"],
      dirs: ["/repo", "/repo/src", "/Applications/Test.app"],
    });
    const countingFs: LauncherFs = {
      ...baseFs,
      stat: async (p) => {
        statCalls += 1;
        return baseFs.stat(p);
      },
    };

    const launcher = createExternalLauncher({
      platform: "darwin",
      getEnv: () => ({
        PATH: "/usr/local/bin",
        HOME: "/Users/jun",
        ELECTRON_RUN_AS_NODE: "1",
        NODE_OPTIONS: "--inspect-brk=9229",
      }),
      homeDirectory: "/Users/jun",
      fs: countingFs,
      spawnDetached: async (req) => {
        spawned.push(req);
      },
      showItemInFolder: (filePath) => {
        revealed.push(filePath);
      },
      openPath: async (filePath) => {
        opened.push(filePath);
        return "";
      },
      now: () => clock,
      cacheTtlMs: 60_000,
    });

    const first = await launcher.getAvailableEditors();
    const afterFirst = statCalls;
    const second = await launcher.getAvailableEditors();
    assert.deepEqual(first, second);
    assert.equal(statCalls, afterFirst, "cached snapshot should not re-stat filesystem");

    clock += 61_000;
    await launcher.getAvailableEditors();
    assert.ok(statCalls > afterFirst, "expired cache should re-probe");

    await launcher.openInEditor({ path: "/repo/src/index.ts", editor: "cursor", line: 24, col: 5 });
    assert.equal(spawned.length, 1);
    assert.equal(spawned[0]!.command, "/usr/local/bin/cursor");
    assert.deepEqual(spawned[0]!.args, ["--classic", "--goto", "/repo/src/index.ts:24:5"]);
    assert.equal(spawned[0]!.env.ELECTRON_RUN_AS_NODE, undefined);
    assert.equal(spawned[0]!.env.NODE_OPTIONS, undefined);

    await launcher.openInEditor({ path: "/repo/src", editor: "cursor" });
    assert.deepEqual(spawned[1]!.args, ["--classic", "--new-window", "/repo/src"]);

    await launcher.revealInFinder("/repo/src/index.ts");
    assert.deepEqual(revealed, ["/repo/src/index.ts"]);

    await launcher.openInEditor({ path: "/repo/src/index.ts", editor: "file-manager", reveal: true });
    assert.deepEqual(revealed, ["/repo/src/index.ts", "/repo/src/index.ts"]);

    await launcher.openInEditor({ path: "/repo/src", editor: "file-manager" });
    assert.deepEqual(opened, ["/repo/src"]);

    // .app bundles must fail closed on openPath rather than executing.
    await assert.rejects(
      () => launcher.openInEditor({ path: "/Applications/Test.app", editor: "file-manager" }),
      /Refusing to open executable or unsafe path/i,
    );
    assert.deepEqual(opened, ["/repo/src"]);
  });

  it("fails closed on dangerous executable extensions, trailing dots/spaces, ADS, and symlinks while allowing safe docs/folders", async () => {
    const opened: string[] = [];
    const fs = makeFakeFs({
      files: [
        "/Applications/NotADir.app",
        "/Applications/NotADirUpper.APP",
        "/repo/a.ts",
        "/repo/notes.txt",
        "/repo/evil.sh",
        "/repo/installer.pkg",
        "/repo/image.dmg",
        "/repo/tool.AppImage",
        "/repo/run.command",
        "/repo/run.command ",
        "/repo/script.JS.",
        "/repo/link.desktop",
      ],
      dirs: ["/repo", "/Applications/Valid.APP"],
      realpaths: {
        "/Applications/Symlink.app": "/repo/evil.sh",
        "/Applications/SymlinkUpper.APP": "/repo/evil.sh",
        "/Applications/SymlinkUpper.APP/": "/repo/evil.sh",
        "/Applications/Valid.APP": "/Applications/Valid.APP",
        "/Applications/Valid.APP/": "/Applications/Valid.APP",
        "/repo/harmless-link.txt": "/repo/evil.sh",
        "/repo/space-link.txt": "/repo/run.command ",
        "/repo/doc-to-app.pdf": "/Applications/Valid.APP",
      },
    });
    const launcher = createExternalLauncher({
      platform: "darwin",
      getEnv: () => ({ PATH: "/usr/bin", HOME: "/Users/jun" }),
      homeDirectory: "/Users/jun",
      fs,
      openPath: async (filePath) => {
        opened.push(filePath);
        return "";
      },
      spawnDetached: async () => {
        throw new Error("should not spawn");
      },
    });

    await assert.rejects(() => launcher.revealInFinder("/repo/missing.ts"), /No file or folder exists/);
    await assert.rejects(() => launcher.revealInFinder("relative/file.ts"), /absolute local path/);
    await assert.rejects(() => launcher.revealInFinder("//network/file.ts"), /absolute local path/);
    await assert.rejects(() => launcher.revealInFinder("-R"), /must not start with '-'/);
    await assert.rejects(
      () => launcher.openInEditor({ path: "/repo", editor: "not-a-real-editor" as never }),
      /Unknown editor/,
    );
    await assert.rejects(
      () => launcher.openInEditor({ path: "relative/Fake.app", editor: "file-manager" }),
      /absolute local path/,
    );
    for (const blocked of [
      "/Applications/NotADir.app",
      "/Applications/NotADirUpper.APP",
      "/Applications/Symlink.app",
      "/Applications/SymlinkUpper.APP/",
      "/Applications/Valid.APP/",
      "/repo/evil.sh",
      "/repo/installer.pkg",
      "/repo/image.dmg",
      "/repo/tool.AppImage",
      "/repo/run.command ",
      "/repo/script.JS.",
      "/repo/link.desktop",
      "/repo/harmless-link.txt",
      "/repo/space-link.txt",
      "/repo/doc-to-app.pdf",
    ]) {
      await assert.rejects(
        () => launcher.openInEditor({ path: blocked, editor: "file-manager" }),
        /Refusing to open executable or unsafe path/i,
        `expected openPath guard to block ${blocked}`,
      );
    }

    // Safe documents and folders still open via openPath; file-manager ignores line/col.
    await launcher.openInEditor({ path: "/repo/a.ts", editor: "file-manager", line: 10, col: 4 });
    await launcher.openInEditor({ path: "/repo", editor: "file-manager" });
    assert.deepEqual(opened, ["/repo/a.ts", "/repo"]);

    // Windows trailing-dot/space & ADS executable bypass attempts must also fail closed.
    const winOpened: string[] = [];
    const winLauncher = createExternalLauncher({
      platform: "win32",
      getEnv: () => ({ PATH: "C:\\Windows\\System32" }),
      homeDirectory: "C:\\Users\\jun",
      fs: makeFakeFs({
        files: [
          "C:\\repo\\payload.exe.",
          "C:\\repo\\script.BAT",
          "C:\\repo\\script.BAT   ",
          "C:\\repo\\cmd.cmd. .",
          "C:\\repo\\macro.vbs::$DATA",
          "C:\\repo\\notes.txt:evil.exe",
          "C:\\repo\\shortcut.lnk",
          "C:\\repo\\site.url",
          "C:\\repo\\readme.md",
          "\\\\evil\\share\\readme.md",
        ],
        dirs: ["C:\\repo"],
        realpaths: {
          "C:\\repo\\win-space-link.txt": "C:\\repo\\script.BAT   ",
          "C:\\repo\\unc-link.md": "\\\\evil\\share\\readme.md",
        },
      }),
      openPath: async (p) => {
        winOpened.push(p);
        return "";
      },
      spawnDetached: async () => {
        throw new Error("should not spawn");
      },
    });
    for (const winBlocked of [
      "C:\\repo\\payload.exe.",
      "C:\\repo\\script.BAT   ",
      "C:\\repo\\win-space-link.txt",
      "C:\\repo\\cmd.cmd. .",
      "C:\\repo\\macro.vbs::$DATA",
      "C:\\repo\\notes.txt:evil.exe",
      "C:\\repo\\shortcut.lnk",
      "C:\\repo\\site.url",
    ]) {
      await assert.rejects(
        () => winLauncher.openInEditor({ path: winBlocked, editor: "file-manager" }),
        /Refusing to open executable or unsafe path/i,
        `expected win32 openPath guard to block ${winBlocked}`,
      );
    }
    await assert.rejects(
      () => winLauncher.openInEditor({ path: "C:\\repo\\unc-link.md", editor: "file-manager" }),
      /absolute local Windows drive path/i,
    );
    await winLauncher.openInEditor({ path: "C:\\repo\\readme.md", editor: "file-manager" });
    await winLauncher.openInEditor({ path: "C:\\repo", editor: "file-manager" });
    assert.deepEqual(winOpened, ["C:\\repo\\readme.md", "C:\\repo"]);
  });

  it("clears inflightSnapshot after a discovery rejection so retries succeed", async () => {
    let fail = true;
    const launcher = createExternalLauncher({
      platform: "darwin",
      getEnv: () => {
        if (fail) throw new Error("transient env read failure");
        return { PATH: "/usr/bin", HOME: "/Users/jun" };
      },
      homeDirectory: "/Users/jun",
      fs: makeFakeFs({}),
    });

    await assert.rejects(() => launcher.getAvailableEditors(), /transient env read failure/);
    fail = false;
    const recovered = await launcher.getAvailableEditors();
    assert.deepEqual(recovered.editors, ["file-manager"]);
  });

  it("invokes Windows .cmd shims through cmd.exe /d /s /c with windowsVerbatimArguments", async () => {
    const spawned: SpawnDetachedRequest[] = [];
    const fs = makeFakeFs({
      files: [
        "C:\\Program Files\\Microsoft VS Code\\bin\\code.cmd",
        "C:\\repo\\src\\index.ts",
      ],
    });
    const launcher = createExternalLauncher({
      platform: "win32",
      getEnv: () => ({
        PATH: "C:\\Program Files\\Microsoft VS Code\\bin",
        PATHEXT: ".CMD;.EXE",
        ComSpec: "C:\\Windows\\System32\\cmd.exe",
      }),
      homeDirectory: "C:\\Users\\jun",
      fs,
      spawnDetached: async (req) => {
        spawned.push(req);
      },
    });

    await launcher.openInEditor({ path: "C:\\repo\\src\\index.ts", editor: "vscode", line: 5, col: 2 });
    assert.equal(spawned.length, 1);
    assert.equal(spawned[0]!.command, "C:\\Windows\\System32\\cmd.exe");
    assert.equal(spawned[0]!.windowsVerbatimArguments, true);
    assert.deepEqual(spawned[0]!.args, [
      "/d",
      "/s",
      "/c",
      '""C:\\Program Files\\Microsoft VS Code\\bin\\code.cmd" "--goto" "C:\\repo\\src\\index.ts:5:2""',
    ]);

    await assert.rejects(
      () => launcher.openInEditor({ path: "\\\\evil\\share\\index.ts", editor: "vscode" }),
      /absolute local Windows drive path/,
    );
    await assert.rejects(
      () => launcher.openInEditor({ path: "C:\\repo\\a&calc.ts", editor: "vscode" }),
      /unsafe characters/,
    );
  });

  it("expands Windows tilde paths from the profile when HOME belongs to another tool", async () => {
    const revealed: string[] = [];
    const launcher = createExternalLauncher({
      platform: "win32",
      getEnv: () => ({ HOME: "C:\\other-tool", USERPROFILE: "C:\\Users\\alice" }),
      fs: makeFakeFs({ files: ["C:\\Users\\alice\\document.txt"], dirs: [] }),
      showItemInFolder: async (path) => { revealed.push(path); },
    });
    await launcher.revealInFinder("~\\document.txt");
    assert.deepEqual(revealed, ["C:\\Users\\alice\\document.txt"]);
  });

  it("normalizes forward slashes to backslashes for Windows explorer.exe (explorer-forward-slash-switch)", async () => {
    const spawned: SpawnDetachedRequest[] = [];
    const fs = makeFakeFs({
      files: ["C:/repo/src/index.ts"],
      dirs: ["C:/repo"],
    });
    const launcher = createExternalLauncher({
      platform: "win32",
      getEnv: () => ({
        PATH: "C:\\Windows\\System32",
        SystemRoot: "D:\\Windows",
      }),
      homeDirectory: "C:\\Users\\jun",
      fs,
      spawnDetached: async (req) => {
        spawned.push(req);
      },
    });

    await launcher.revealInFinder("C:/repo/src/index.ts");
    await launcher.openInEditor({ path: "C:/repo", editor: "file-manager" });

    assert.equal(spawned.length, 2);
    assert.equal(spawned[0]!.command, "explorer.exe");
    assert.deepEqual(spawned[0]!.args, ["/select,C:\\repo\\src\\index.ts"]);
    assert.equal(spawned[1]!.command, "explorer.exe");
    assert.deepEqual(spawned[1]!.args, ["C:\\repo"]);

    const revealed: string[] = [];
    const opened: string[] = [];
    const electronLauncher = createExternalLauncher({
      platform: "win32",
      getEnv: () => ({ PATH: "C:\\Windows\\System32" }),
      homeDirectory: "C:\\Users\\jun",
      fs,
      showItemInFolder: async (p) => {
        revealed.push(p);
      },
      openPath: async (p) => {
        opened.push(p);
        return "";
      },
      spawnDetached: async () => {
        throw new Error("should not spawn when Electron shell callbacks are injected");
      },
    });
    await electronLauncher.revealInFinder("C:/repo/src/index.ts");
    await electronLauncher.openInEditor({ path: "C:/repo", editor: "file-manager" });
    assert.deepEqual(revealed, ["C:\\repo\\src\\index.ts"]);
    assert.deepEqual(opened, ["C:\\repo"]);
  });

  it("reads Windows SystemRoot and ComSpec case-insensitively on plain-object env copies", async () => {
    const spawned: SpawnDetachedRequest[] = [];
    const fs = makeFakeFs({
      files: [
        "C:\\Tools\\code.cmd",
        "C:\\repo\\index.ts",
      ],
    });
    const launcher = createExternalLauncher({
      platform: "win32",
      getEnv: () => ({
        Path: "C:\\Tools",
        PATHEXT: ".CMD;.EXE",
        SystemRoot: "D:\\WinCustom",
      }),
      homeDirectory: "C:\\Users\\jun",
      fs,
      spawnDetached: async (req) => {
        spawned.push(req);
      },
    });

    await launcher.openInEditor({ path: "C:\\repo\\index.ts", editor: "vscode" });
    assert.equal(spawned.length, 1);
    assert.equal(spawned[0]!.command, "D:\\WinCustom\\System32\\cmd.exe");
  });
});
