import assert from "node:assert/strict";
import { link, mkdtemp, rm, symlink, truncate, unlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import {
  ImageReadError,
  MAX_IMAGE_BYTES,
  MAX_TOTAL_IMAGE_BYTES,
  buildMuseInputParts,
  readRegularImageFile,
  sameFileIdentity,
} from "../src/engines/muse/attachments.ts";
import { museEngine } from "../src/engines/muse/index.ts";
import type { EngineEvent, EngineInput, InitializeParams } from "../src/protocol.ts";
import * as fixture from "./fakes/muse-sdk.ts";

const fixturePath = fileURLToPath(new URL("./fakes/muse-sdk.ts", import.meta.url));
type Attachment = EngineInput["attachments"][number];

const attachment = (
  id: string,
  type: Attachment["type"],
  mimeType: string,
  path: string | null,
  name = `${id}.png`,
): Attachment => ({ id, type, mimeType, path, name, sizeBytes: 4 });

const init: InitializeParams = {
  protocol: 1,
  engine: "muse",
  threadId: "t-img",
  cwd: "/tmp",
  resume: null,
  modelSelection: { instanceId: "muse", model: "muse-example" },
  runtimeMode: "full-access",
  mcp: { url: "http://127.0.0.1:9/mcp", bearerToken: "dummy" },
  instructions: null,
  launch: { binary: process.execPath, args: [], env: {} },
};
const settings = { modelSelection: init.modelSelection, runtimeMode: init.runtimeMode };

function setup() {
  fixture.reset();
  process.env.GOAT2_ENGINE_HELPER_SDK_MUSE = fixturePath;
  const events: EngineEvent[] = [];
  const waiters = new Set<() => void>();
  const host = {
    emit: (event: EngineEvent) => {
      events.push(event);
      for (const check of [...waiters]) check();
    },
    fail: (reason: string) => {
      throw new Error(reason);
    },
    log: () => {},
    now: () => "2026-01-01T00:00:00Z",
  };
  const wait = (predicate: (event: EngineEvent) => boolean) =>
    new Promise<EngineEvent>((resolve, reject) => {
      const timer = setTimeout(() => {
        waiters.delete(check);
        reject(new Error("Expected Muse event did not arrive"));
      }, 5_000);
      const check = () => {
        const found = events.find(predicate);
        if (found) {
          clearTimeout(timer);
          waiters.delete(check);
          resolve(found);
        }
      };
      waiters.add(check);
      check();
    });
  return { host, events, wait };
}

test("buildMuseInputParts encodes all supported image types and rejects non-image or broken attachments", async () => {
  const bytes = Buffer.from([0x89, 0x50, 0x4e, 0x47]);
  const expectedBase64 = bytes.toString("base64");
  const readBytes = async (path: string) => {
    if (path === "/saved/empty.png") return new Uint8Array();
    if (path === "/saved/unreadable.png") throw new Error("ENOENT");
    return bytes;
  };

  const built = await buildMuseInputParts(
    [
      {
        inputId: "i1",
        text: "Inspect these",
        attachments: [
          attachment("a1", "image", "IMAGE/PNG", "/saved/a1.png", "a1.png"),
          attachment("a2", "image", "image/jpeg", "/saved/a2.jpg", "a2.jpg"),
          attachment("a3", "image", "image/gif", "/saved/a3.gif", "a3.gif"),
          attachment("a4", "image", "image/webp", "/saved/a4.webp", "a4.webp"),
        ],
      },
    ],
    { preamble: "system preamble", readBytes },
  );
  assert.deepEqual(built, {
    ok: true,
    parts: [
      { type: "text", text: "system preamble" },
      {
        type: "text",
        text: [
          "Inspect these",
          '[Attached image "a1.png" is saved at: /saved/a1.png]',
          '[Attached image "a2.jpg" is saved at: /saved/a2.jpg]',
          '[Attached image "a3.gif" is saved at: /saved/a3.gif]',
          '[Attached image "a4.webp" is saved at: /saved/a4.webp]',
        ].join("\n\n"),
      },
      { type: "image", base64Data: expectedBase64, mediaType: "image/png" },
      { type: "image", base64Data: expectedBase64, mediaType: "image/jpeg" },
      { type: "image", base64Data: expectedBase64, mediaType: "image/gif" },
      { type: "image", base64Data: expectedBase64, mediaType: "image/webp" },
    ],
  });

  // Non-image attachment fails cleanly.
  assert.deepEqual(
    await buildMuseInputParts(
      [{ inputId: "i2", text: "read pdf", attachments: [attachment("doc", "file", "application/pdf", "/saved/doc.pdf", "doc.pdf")] }],
      { readBytes },
    ),
    { ok: false, reason: "Muse only supports image attachments" },
  );

  // Unsupported image MIME type fails cleanly.
  assert.deepEqual(
    await buildMuseInputParts(
      [{ inputId: "i3", text: "svg", attachments: [attachment("svg", "image", "image/svg+xml", "/saved/a.svg", "a.svg")] }],
      { readBytes },
    ),
    { ok: false, reason: "Muse only supports PNG, JPEG, GIF, and WebP images" },
  );

  // Missing or relative path fails cleanly.
  for (const badPath of [null, "", "relative/a.png"]) {
    assert.deepEqual(
      await buildMuseInputParts(
        [{ inputId: "i4", text: "", attachments: [attachment("miss", "image", "image/png", badPath)] }],
        { readBytes },
      ),
      { ok: false, reason: "Muse image attachment is missing" },
    );
  }

  // Unreadable or empty image fails cleanly without leaking path.
  for (const badPath of ["/saved/unreadable.png", "/saved/empty.png"]) {
    assert.deepEqual(
      await buildMuseInputParts(
        [{ inputId: "i5", text: "", attachments: [attachment("bad", "image", "image/png", badPath)] }],
        { readBytes },
      ),
      { ok: false, reason: "Cannot read Muse image" },
    );
  }

  // Neither text nor image fails cleanly even if preamble is set.
  assert.deepEqual(
    await buildMuseInputParts([{ inputId: "i6", text: "", attachments: [] }], { preamble: "p", readBytes }),
    { ok: false, reason: "Muse needs text or an image" },
  );

  // Whitespace-padded MIME type is trimmed and normalized.
  const padded = await buildMuseInputParts(
    [{ inputId: "i7", text: "", attachments: [attachment("pad", "image", "  IMAGE/PNG  ", "/saved/pad.png")] }],
    { readBytes },
  );
  assert.equal(padded.ok, true);
  if (padded.ok) {
    assert.deepEqual(padded.parts[1], {
      type: "image",
      base64Data: expectedBase64,
      mediaType: "image/png",
    });
  }
});

test("buildMuseInputParts enforces per-image and per-turn byte caps and refuses symlinks and non-regular files", async () => {
  // Declared sizeBytes above MAX_IMAGE_BYTES is rejected before touching disk.
  let readCalled = false;
  const tooBigMeta = await buildMuseInputParts(
    [
      {
        inputId: "m1",
        text: "",
        attachments: [
          { ...attachment("huge", "image", "image/png", "/saved/huge.png"), sizeBytes: MAX_IMAGE_BYTES + 1 },
        ],
      },
    ],
    {
      readBytes: async () => {
        readCalled = true;
        return new Uint8Array([1]);
      },
    },
  );
  assert.deepEqual(tooBigMeta, { ok: false, reason: "Muse image attachment is too large" });
  assert.equal(readCalled, false);

  // Declared total sizeBytes across multiple images above MAX_TOTAL_IMAGE_BYTES is rejected.
  const tooBigTotalMeta = await buildMuseInputParts(
    [
      {
        inputId: "m2",
        text: "",
        attachments: Array.from({ length: 5 }, (_, index) => ({
          ...attachment(`img-${index}`, "image", "image/png", `/saved/${index}.png`),
          sizeBytes: MAX_IMAGE_BYTES,
        })),
      },
    ],
    { readBytes: async () => new Uint8Array([1, 2, 3, 4]) },
  );
  assert.equal(MAX_IMAGE_BYTES * 5 > MAX_TOTAL_IMAGE_BYTES, true);
  assert.deepEqual(tooBigTotalMeta, {
    ok: false,
    reason: "Muse image attachments exceed the total size limit",
  });

  // Actual byte payloads exceeding per-image or per-turn caps are rejected even if metadata lied.
  const actualPerImage = await buildMuseInputParts(
    [{ inputId: "a1", text: "", attachments: [attachment("lied", "image", "image/png", "/saved/lied.png")] }],
    { maxImageBytes: 8, maxTotalImageBytes: 16, readBytes: async () => new Uint8Array(9) },
  );
  assert.deepEqual(actualPerImage, { ok: false, reason: "Muse image attachment is too large" });

  const actualTotal = await buildMuseInputParts(
    [
      {
        inputId: "a2",
        text: "",
        attachments: [
          attachment("one", "image", "image/png", "/saved/one.png"),
          attachment("two", "image", "image/png", "/saved/two.png"),
        ],
      },
    ],
    { maxImageBytes: 8, maxTotalImageBytes: 12, readBytes: async () => new Uint8Array(7) },
  );
  assert.deepEqual(actualTotal, {
    ok: false,
    reason: "Muse image attachments exceed the total size limit",
  });

  // Real filesystem checks: symlink, directory, and oversized regular file (> MAX_IMAGE_BYTES).
  const dir = await mkdtemp(join(tmpdir(), "goat2-muse-fs-"));
  try {
    const realFile = join(dir, "real.png");
    const linkFile = join(dir, "link.png");
    const sparseBig = join(dir, "sparse-big.png");
    await writeFile(realFile, Buffer.from([1, 2, 3, 4]));
    await symlink(realFile, linkFile);
    await writeFile(sparseBig, Buffer.alloc(0));
    await truncate(sparseBig, MAX_IMAGE_BYTES + 1);

    // Symlink rejected via O_NOFOLLOW.
    const symlinkRes = await buildMuseInputParts([
      { inputId: "fs1", text: "", attachments: [attachment("link", "image", "image/png", linkFile)] },
    ]);
    assert.deepEqual(symlinkRes, { ok: false, reason: "Cannot read Muse image" });

    // Directory (non-regular file) rejected via fstat().isFile().
    const dirRes = await buildMuseInputParts([
      { inputId: "fs2", text: "", attachments: [attachment("dir", "image", "image/png", dir)] },
    ]);
    assert.deepEqual(dirRes, { ok: false, reason: "Cannot read Muse image" });

    // Oversized file on disk rejected by fstat().size before reading.
    const bigDiskRes = await buildMuseInputParts([
      { inputId: "fs3", text: "", attachments: [attachment("big", "image", "image/png", sparseBig)] },
    ]);
    assert.deepEqual(bigDiskRes, { ok: false, reason: "Muse image attachment is too large" });
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

test("Muse startTurn and steer send image attachments to the fake SDK and decline non-image attachments cleanly", async () => {
  const dir = await mkdtemp(join(tmpdir(), "goat2-muse-img-"));
  const imagePath = join(dir, "shot.png");
  const filePath = join(dir, "notes.txt");
  const payload = Buffer.from("fake-png-bytes");
  await writeFile(imagePath, payload);
  await writeFile(filePath, "plain text");

  const h = setup();
  const session = await museEngine.start(init, h.host);
  try {
    // Non-image attachment declines before reaching the SDK.
    const declined = await session.startTurn(
      [{ inputId: "bad", text: "see file", attachments: [attachment("f1", "file", "text/plain", filePath, "notes.txt")] }],
      settings,
    );
    assert.deepEqual(declined, { status: "declined", reason: "Muse only supports image attachments" });
    assert.equal(fixture.calls.filter((c) => c.method === "turn/start").length, 0);

    // Image-only turn succeeds and reaches turn/start with exact SDK image part shape.
    const imageOnly = await session.startTurn(
      [{ inputId: "img-only", text: "", attachments: [attachment("p1", "image", "image/png", imagePath, "shot.png")] }],
      settings,
    );
    assert.equal(imageOnly.status, "accepted");
    await h.wait((e) => e.type === "turn_finished");
    const firstStart = fixture.calls.findLast((c) => c.method === "turn/start")!;
    assert.equal(firstStart.params.displayText, "Image attachment");
    assert.deepEqual(firstStart.params.input, [
      { type: "text", text: `[Attached image "shot.png" is saved at: ${imagePath}]` },
      { type: "image", base64Data: payload.toString("base64"), mediaType: "image/png" },
    ]);

    // Steer with an image attachment succeeds; steer with a non-image declines cleanly.
    const held = await session.startTurn([{ inputId: "hold", text: "hold", attachments: [] }], settings);
    assert.equal(held.status, "accepted");
    if (held.status !== "accepted") throw new Error("expected held turn");

    const badSteer = await session.steer(held.turnId, [
      { inputId: "bad-steer", text: "attach", attachments: [attachment("f2", "file", "text/plain", filePath, "notes.txt")] },
    ]);
    assert.deepEqual(badSteer, { status: "declined", reason: "Muse only supports image attachments" });
    assert.equal(fixture.calls.filter((c) => c.method === "turn/steer").length, 0);

    const goodSteer = await session.steer(held.turnId, [
      { inputId: "img-steer", text: "check this too", attachments: [attachment("p2", "image", "image/png", imagePath, "shot.png")] },
    ]);
    assert.deepEqual(goodSteer, { status: "accepted" });
    const steerCall = fixture.calls.findLast((c) => c.method === "turn/steer")!;
    assert.deepEqual(steerCall.params.input, [
      { type: "text", text: `check this too\n\n[Attached image "shot.png" is saved at: ${imagePath}]` },
      { type: "image", base64Data: payload.toString("base64"), mediaType: "image/png" },
    ]);
    await session.interrupt(held.turnId);
  } finally {
    await session.shutdown();
    delete process.env.GOAT2_ENGINE_HELPER_SDK_MUSE;
    await rm(dir, { recursive: true, force: true });
  }
});

test("readRegularImageFile refuses symlinks even when O_NOFOLLOW is unavailable (node-windows-no-nofollow-flag)", async () => {
  const dir = await mkdtemp(join(tmpdir(), "muse-nofollow-"));
  try {
    const target = join(dir, "real.png");
    const linkPath = join(dir, "link.png");
    const payload = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
    await writeFile(target, payload);

    // Regular file succeeds when noFollowFlag is undefined (Windows simulation & real Windows NTFS).
    const read = await readRegularImageFile(target, MAX_IMAGE_BYTES, { noFollowFlag: undefined });
    assert.deepEqual(Buffer.from(read), payload);

    // Symlink MUST still be refused when O_NOFOLLOW is undefined (skip symlink creation on
    // non-Developer-Mode Windows where creating a file symlink returns EPERM).
    let symlinkCreated = false;
    try {
      await symlink(target, linkPath);
      symlinkCreated = true;
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== "EPERM") {
        throw error;
      }
    }
    if (symlinkCreated) {
      await assert.rejects(
        readRegularImageFile(linkPath, MAX_IMAGE_BYTES, { noFollowFlag: undefined }),
        (err: unknown) => err instanceof ImageReadError && err.code === "unreadable",
      );
    }

    // Deterministic TOCTOU race: swapping a verified regular file to a different file (via symlink
    // or hardlink) between pre-open lstat and open MUST fail closed because handle identity differs
    // from pre-open lstat identity.
    const decoy = join(dir, "decoy.png");
    const secret = join(dir, "secret.png");
    await writeFile(decoy, payload);
    await writeFile(secret, Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x01, 0x02, 0x03, 0x04]));
    await assert.rejects(
      readRegularImageFile(decoy, MAX_IMAGE_BYTES, {
        noFollowFlag: undefined,
        onBeforeOpenForTest: async () => {
          await unlink(decoy);
          await link(secret, decoy);
        },
      }),
      (err: unknown) => err instanceof ImageReadError && err.code === "unreadable",
    );
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

test("sameFileIdentity handles Windows NTFS lstat dev=0n vs fstat volume serial and rejects mismatches", () => {
  // Real Windows NTFS observed on DESKTOP-7ITA50E: lstat() yields dev=0n while fstat() yields
  // the NTFS volume serial number, with identical 64-bit FileId ino and birthtimeNs.
  assert.equal(
    sameFileIdentity(
      { dev: 0n, ino: 5629499537766426n, birthtimeNs: 1796654800886690500n },
      { dev: 4030177466n, ino: 5629499537766426n, birthtimeNs: 1796654800886690500n },
      { allowZeroDev: true },
    ),
    true,
  );
  // Strict mode (POSIX and handle-to-handle comparison) MUST reject dev=0n vs non-zero dev.
  assert.equal(
    sameFileIdentity(
      { dev: 0n, ino: 5629499537766426n, birthtimeNs: 1796654800886690500n },
      { dev: 4030177466n, ino: 5629499537766426n, birthtimeNs: 1796654800886690500n },
      { allowZeroDev: false },
    ),
    false,
  );
  // Different non-zero devices with colliding inode MUST fail closed even with allowZeroDev.
  assert.equal(
    sameFileIdentity(
      { dev: 100n, ino: 5629499537766426n, birthtimeNs: 1796654800886690500n },
      { dev: 200n, ino: 5629499537766426n, birthtimeNs: 1796654800886690500n },
      { allowZeroDev: true },
    ),
    false,
  );
  // Different birthtimeNs with colliding inode MUST fail closed even when dev=0n.
  assert.equal(
    sameFileIdentity(
      { dev: 0n, ino: 5629499537766426n, birthtimeNs: 1796654800886690500n },
      { dev: 4030177466n, ino: 5629499537766426n, birthtimeNs: 1796654800886690999n },
      { allowZeroDev: true },
    ),
    false,
  );
  // Different inodes MUST fail closed even when dev=0n.
  assert.equal(
    sameFileIdentity(
      { dev: 0n, ino: 5629499537766426n },
      { dev: 4030177466n, ino: 5629499537766427n },
      { allowZeroDev: true },
    ),
    false,
  );
  // Missing/zero inode MUST fail closed.
  assert.equal(
    sameFileIdentity({ dev: 4030177466n, ino: 0n }, { dev: 4030177466n, ino: 0n }, { allowZeroDev: true }),
    false,
  );
});
