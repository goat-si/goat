import assert from "node:assert/strict";
import * as NodeFS from "node:fs/promises";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import { test } from "node:test";

import {
  MacSnapShotCapturer,
  MacSnapShotError,
  PNG_MAGIC_BYTES,
  SCREENCAPTURE_BINARY,
  captureMacSnapShot,
  isPngBuffer,
  type ScreenRecordingAccessStatus,
} from "./index.ts";

const FAKE_PNG = new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x01]);

test("rejects non-macOS platforms before checking TCC or spawning", async () => {
  let tccChecked = false;
  let spawned = false;

  await assert.rejects(
    () =>
      captureMacSnapShot(
        { mode: "interactive" },
        {
          platform: "linux",
          checkScreenRecordingAccess: () => {
            tccChecked = true;
            return "granted";
          },
          execFile: async () => {
            spawned = true;
            return { stdout: "", stderr: "" };
          },
        },
      ),
    (err: unknown) => err instanceof MacSnapShotError && err.code === "UNSUPPORTED_PLATFORM",
  );

  assert.equal(tccChecked, false);
  assert.equal(spawned, false);
});

for (const status of ["denied", "restricted", "not-determined", "unknown"] as const) {
  test(`TCC Screen Recording '${status}' fails closed before touching disk or spawning screencapture`, async () => {
    let mkdtempCalled = false;
    let execFileCalled = false;

    await assert.rejects(
      () =>
        captureMacSnapShot(
          { mode: "display" },
          {
            platform: "darwin",
            checkScreenRecordingAccess: (): ScreenRecordingAccessStatus => status,
            mkdtemp: async (prefix) => {
              mkdtempCalled = true;
              return `${prefix}never`;
            },
            execFile: async () => {
              execFileCalled = true;
              return { stdout: "", stderr: "" };
            },
          },
        ),
      (err: unknown) =>
        err instanceof MacSnapShotError &&
        err.code === "SCREEN_RECORDING_PERMISSION_DENIED" &&
        err.accessStatus === status,
    );

    assert.equal(mkdtempCalled, false);
    assert.equal(execFileCalled, false);
  });
}

test("successful captures pass exact argv per mode and always clean up temp dir", async () => {
  const cases: ReadonlyArray<{
    readonly name: string;
    readonly options: Parameters<typeof captureMacSnapShot>[0];
    readonly expectedLeadingArgs: readonly string[];
  }> = [
    {
      name: "interactive",
      options: { mode: "interactive" },
      expectedLeadingArgs: ["-x", "-t", "png", "-i"],
    },
    {
      name: "window interactive",
      options: { mode: "window", includeShadow: false },
      expectedLeadingArgs: ["-x", "-t", "png", "-o", "-i", "-W"],
    },
    {
      name: "window by id",
      options: { mode: "window", windowId: 42 },
      expectedLeadingArgs: ["-x", "-t", "png", "-l", "42"],
    },
    {
      name: "display by index",
      options: { mode: "display", displayIndex: 2 },
      expectedLeadingArgs: ["-x", "-t", "png", "-D", "2"],
    },
    {
      name: "rect",
      options: { mode: "rect", rect: { x: 10.4, y: 20.6, width: 300, height: 200 } },
      expectedLeadingArgs: ["-x", "-t", "png", "-R", "10,21,300,200"],
    },
  ];

  for (const testCase of cases) {
    let capturedDir = "";
    let seenBinary = "";
    let seenArgs: readonly string[] = [];

    const capturer = new MacSnapShotCapturer({
      platform: "darwin",
      checkScreenRecordingAccess: () => "granted",
      mkdtemp: async (prefix) => {
        capturedDir = await NodeFS.mkdtemp(prefix);
        return capturedDir;
      },
      execFile: async (file, args) => {
        seenBinary = file;
        seenArgs = args;
        const outputPath = args[args.length - 1];
        assert.ok(outputPath !== undefined);
        await NodeFS.writeFile(outputPath, FAKE_PNG);
        return { stdout: "", stderr: "" };
      },
      tmpdir: () => NodeOS.tmpdir(),
    });

    const result = await capturer.capture(testCase.options);
    assert.equal(seenBinary, SCREENCAPTURE_BINARY, testCase.name);
    assert.deepEqual(
      seenArgs.slice(0, -1),
      [...testCase.expectedLeadingArgs],
      testCase.name,
    );
    assert.equal(
      seenArgs[seenArgs.length - 1],
      NodePath.join(capturedDir, "capture.png"),
      testCase.name,
    );
    assert.equal(result.mimeType, "image/png");
    assert.equal(result.mode, testCase.options.mode);
    assert.equal(result.byteLength, FAKE_PNG.byteLength);
    assert.deepEqual(result.bytes, FAKE_PNG);

    // Temp directory MUST be deleted after capture completes.
    await assert.rejects(() => NodeFS.stat(capturedDir));
  }
});

test("interactive user cancel (exit 0 without output file) throws CAPTURE_CANCELLED and cleans temp dir", async () => {
  let capturedDir = "";

  await assert.rejects(
    () =>
      captureMacSnapShot(
        { mode: "interactive" },
        {
          platform: "darwin",
          checkScreenRecordingAccess: () => "granted",
          mkdtemp: async (prefix) => {
            capturedDir = await NodeFS.mkdtemp(prefix);
            return capturedDir;
          },
          execFile: async () => ({ stdout: "", stderr: "" }),
        },
      ),
    (err: unknown) => err instanceof MacSnapShotError && err.code === "CAPTURE_CANCELLED",
  );

  assert.notEqual(capturedDir, "");
  await assert.rejects(() => NodeFS.stat(capturedDir));
});

test("screencapture failure, timeout, and empty output throw typed errors and clean temp dir", async () => {
  // 1. Process failure
  let dir1 = "";
  await assert.rejects(
    () =>
      captureMacSnapShot(
        { mode: "display" },
        {
          platform: "darwin",
          checkScreenRecordingAccess: () => "granted",
          mkdtemp: async (prefix) => {
            dir1 = await NodeFS.mkdtemp(prefix);
            return dir1;
          },
          execFile: async () => {
            throw new Error("exit status 1");
          },
        },
      ),
    (err: unknown) => err instanceof MacSnapShotError && err.code === "CAPTURE_FAILED",
  );
  await assert.rejects(() => NodeFS.stat(dir1));

  // 2. Timeout
  let dir2 = "";
  await assert.rejects(
    () =>
      captureMacSnapShot(
        { mode: "display", timeoutMs: 1_500 },
        {
          platform: "darwin",
          checkScreenRecordingAccess: () => "granted",
          mkdtemp: async (prefix) => {
            dir2 = await NodeFS.mkdtemp(prefix);
            return dir2;
          },
          execFile: async () => {
            const timeoutErr = Object.assign(new Error("timed out"), {
              killed: true,
              signal: "SIGTERM",
            });
            throw timeoutErr;
          },
        },
      ),
    (err: unknown) => err instanceof MacSnapShotError && err.code === "CAPTURE_TIMEOUT",
  );
  await assert.rejects(() => NodeFS.stat(dir2));

  // 3. Empty file
  let dir3 = "";
  await assert.rejects(
    () =>
      captureMacSnapShot(
        { mode: "display" },
        {
          platform: "darwin",
          checkScreenRecordingAccess: () => "granted",
          mkdtemp: async (prefix) => {
            dir3 = await NodeFS.mkdtemp(prefix);
            return dir3;
          },
          execFile: async (_file, args) => {
            const outputPath = args[args.length - 1];
            assert.ok(outputPath !== undefined);
            await NodeFS.writeFile(outputPath, new Uint8Array(0));
            return { stdout: "", stderr: "" };
          },
        },
      ),
    (err: unknown) => err instanceof MacSnapShotError && err.code === "CAPTURE_EMPTY",
  );
  await assert.rejects(() => NodeFS.stat(dir3));
});

test("ERR_CHILD_PROCESS_STDIO_MAXBUFFER and external SIGKILL report CAPTURE_FAILED instead of CAPTURE_TIMEOUT", async () => {
  for (const simulatedError of [
    Object.assign(new Error("stdout maxBuffer length exceeded"), {
      code: "ERR_CHILD_PROCESS_STDIO_MAXBUFFER",
      killed: true,
      signal: "SIGTERM",
    }),
    Object.assign(new Error("killed externally"), {
      killed: false,
      signal: "SIGKILL",
    }),
  ]) {
    let dir = "";
    await assert.rejects(
      () =>
        captureMacSnapShot(
          { mode: "display", timeoutMs: 5_000 },
          {
            platform: "darwin",
            checkScreenRecordingAccess: () => "granted",
            mkdtemp: async (prefix) => {
              dir = await NodeFS.mkdtemp(prefix);
              return dir;
            },
            execFile: async () => {
              throw simulatedError;
            },
          },
        ),
      (err: unknown) => err instanceof MacSnapShotError && err.code === "CAPTURE_FAILED",
    );
    await assert.rejects(() => NodeFS.stat(dir));
  }
});

test("sub-pixel rect dimensions that round to zero are rejected before TCC or disk access", async () => {
  for (const rect of [
    { x: 0, y: 0, width: 0.4, height: 100 },
    { x: 0, y: 0, width: 100, height: 0.4 },
  ]) {
    let tccChecked = false;
    let mkdtempCalled = false;

    await assert.rejects(
      () =>
        captureMacSnapShot(
          { mode: "rect", rect },
          {
            platform: "darwin",
            checkScreenRecordingAccess: () => {
              tccChecked = true;
              return "granted";
            },
            mkdtemp: async (prefix) => {
              mkdtempCalled = true;
              return `${prefix}never`;
            },
          },
        ),
      (err: unknown) =>
        err instanceof MacSnapShotError &&
        err.code === "CAPTURE_FAILED" &&
        /rounded width and height/.test(err.message),
    );

    assert.equal(tccChecked, false);
    assert.equal(mkdtempCalled, false);
  }
});

test("isPngBuffer validates the exact 8-byte PNG signature", () => {
  assert.equal(isPngBuffer(new Uint8Array(PNG_MAGIC_BYTES)), true);
  assert.equal(isPngBuffer(FAKE_PNG), true);
  assert.equal(isPngBuffer(new Uint8Array(0)), false);
  assert.equal(isPngBuffer(PNG_MAGIC_BYTES.slice(0, 7)), false);
  // JPEG SOI header
  assert.equal(isPngBuffer(new Uint8Array([0xff, 0xd8, 0xff, 0xe0, 0x00, 0x10, 0x4a, 0x46])), false);
  // HTML payload
  assert.equal(isPngBuffer(new TextEncoder().encode("<html>not a png</html>")), false);
  // Single flipped byte in PNG signature
  const corrupted = new Uint8Array(FAKE_PNG);
  corrupted[7] = 0x0b;
  assert.equal(isPngBuffer(corrupted), false);
});

test("rejects truncated (<8 bytes) and non-PNG buffers with CAPTURE_INVALID_PNG and cleans temp dir", async () => {
  const invalidPayloads: ReadonlyArray<{ readonly label: string; readonly data: Uint8Array }> = [
    { label: "truncated 4 bytes", data: new Uint8Array([0x89, 0x50, 0x4e, 0x47]) },
    { label: "truncated 7 bytes", data: PNG_MAGIC_BYTES.slice(0, 7) },
    { label: "jpeg magic", data: new Uint8Array([0xff, 0xd8, 0xff, 0xe0, 0x00, 0x10, 0x4a, 0x46, 0x49, 0x46]) },
    { label: "html error page", data: new TextEncoder().encode("<!doctype html><html>error</html>") },
  ];

  for (const payload of invalidPayloads) {
    let dir = "";
    await assert.rejects(
      () =>
        captureMacSnapShot(
          { mode: "display" },
          {
            platform: "darwin",
            checkScreenRecordingAccess: () => "granted",
            mkdtemp: async (prefix) => {
              dir = await NodeFS.mkdtemp(prefix);
              return dir;
            },
            execFile: async (_file, args) => {
              const outputPath = args[args.length - 1];
              assert.ok(outputPath !== undefined, payload.label);
              await NodeFS.writeFile(outputPath, payload.data);
              return { stdout: "", stderr: "" };
            },
          },
        ),
      (err: unknown) => err instanceof MacSnapShotError && err.code === "CAPTURE_INVALID_PNG",
      payload.label,
    );
    assert.notEqual(dir, "", payload.label);
    await assert.rejects(() => NodeFS.stat(dir));
  }
});
