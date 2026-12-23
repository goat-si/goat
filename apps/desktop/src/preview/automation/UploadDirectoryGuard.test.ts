import assert from "node:assert/strict";
import * as fs from "node:fs/promises";
import { tmpdir } from "node:os";
import * as path from "node:path";
import { afterEach, beforeEach, describe, it } from "node:test";
import { checkUploadDirectory, isSecretUploadPath, UPLOAD_DIRECTORY_LIMITS } from "./UploadDirectoryGuard.ts";

describe("checkUploadDirectory", () => {
  let root = "";
  let album = "";
  const put = async (relative: string, content = "x"): Promise<void> => {
    await fs.mkdir(path.dirname(path.join(album, relative)), { recursive: true });
    await fs.writeFile(path.join(album, relative), content);
  };
  const check = (options: Parameters<typeof checkUploadDirectory>[1] = {}) => checkUploadDirectory(album, { home: path.join(root, "home"), ...options });
  const refusal = async (options?: Parameters<typeof checkUploadDirectory>[1]): Promise<string> => {
    const result = await check(options);
    return result.ok ? "accepted" : result.message;
  };

  beforeEach(async () => {
    root = await fs.realpath(await fs.mkdtemp(path.join(tmpdir(), "goat2-upload-dir-")));
    album = path.join(root, "album");
    await fs.mkdir(album);
    await fs.mkdir(path.join(root, "home"));
  });
  afterEach(async () => fs.rm(root, { recursive: true, force: true }));

  it("accepts a plain folder tree and answers its canonical path", async () => {
    await put("a.txt");
    await put("sub/b.txt");
    await put(".env.example");
    assert.deepEqual(await check(), { ok: true, directory: album });
  });

  it("refuses symbolic links at the directory, on a file and on a folder", { skip: process.platform === "win32" ? "links need a privilege there" : false }, async () => {
    await put("a.txt");
    const link = path.join(root, "link");
    await fs.symlink(album, link);
    assert.deepEqual(await checkUploadDirectory(link), { ok: false, message: "upload directory must not be a symbolic link." });
    for (const target of [path.join(album, "a.txt"), path.join(root, "home")]) {
      const inner = path.join(album, "inner");
      await fs.symlink(target, inner);
      assert.match(await refusal(), /contains a symbolic link/);
      await fs.rm(inner);
    }
  });

  it("refuses credential files and folders wherever they sit", async () => {
    for (const secret of [".ssh/config", "sub/.aws/x", ".git/HEAD", ".env", "sub/.env.local", "deep/id_ed25519.pub", "tls/server.PEM", ".config/gh/hosts.yml", ".npmrc"]) {
      await put("ok.txt");
      await put(secret);
      assert.match(await refusal(), /credential/, secret);
      await fs.rm(album, { recursive: true });
      await fs.mkdir(album);
    }
    const inside = path.join(root, ".ssh", "keys");
    await fs.mkdir(inside, { recursive: true });
    await fs.writeFile(path.join(inside, "a"), "x");
    assert.deepEqual(await checkUploadDirectory(inside), { ok: false, message: "upload directory is a credential location." });
    assert.equal(isSecretUploadPath("C:\\Users\\jun\\.SSH. \\known_hosts"), true);
    assert.equal(isSecretUploadPath("/work/keyboard/notes.txt"), false);
  });

  it("refuses the home folder and everything above it", async () => {
    await put("a.txt");
    assert.match(await refusal({ home: album }), /too broad/);
    assert.match(await refusal({ home: path.join(album, "nested") }), /too broad/);
  });

  it("bounds files, entries, depth and total bytes, and refuses an empty tree", async () => {
    assert.match(await refusal(), /no files/);
    await put("a.txt", "12345");
    await put("sub/b.txt", "12345");
    const limits = (over: Partial<typeof UPLOAD_DIRECTORY_LIMITS>) => ({ limits: { ...UPLOAD_DIRECTORY_LIMITS, ...over } });
    assert.match(await refusal(limits({ maxFiles: 1 })), /more than 1 files/);
    assert.match(await refusal(limits({ maxEntries: 2 })), /more than 2 entries/);
    assert.match(await refusal(limits({ maxDepth: 0 })), /deeper than 0/);
    assert.match(await refusal(limits({ maxTotalBytes: 9 })), /larger than 9 bytes/);
    assert.deepEqual(await check(limits({ maxFiles: 2, maxEntries: 3, maxDepth: 1, maxTotalBytes: 10 })), { ok: true, directory: album });
    assert.match(await refusal({ expired: () => true }), /deadline/);
  });

  it("refuses a file and a missing path", async () => {
    await put("a.txt");
    assert.equal((await checkUploadDirectory(path.join(album, "a.txt"))).ok, false);
    assert.equal((await checkUploadDirectory(path.join(album, "missing"))).ok, false);
  });
});
