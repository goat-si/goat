import assert from "node:assert/strict";
import { generateKeyPairSync, sign } from "node:crypto";
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, it } from "node:test";
import { createDesktopUpdaterBackend } from "./desktopUpdateBackend.ts";
import { createCanonicalManifestPayload } from "./updateIntegrity.ts";
import { FakeIpcMain, makeIdleWork, makeSignedFixture } from "../test-fixtures/updaterBackendTestkit.ts";

const tempDirs: string[] = [];

async function makeTempDir(): Promise<string> {
  const dir = await mkdtemp(join(tmpdir(), "goat2-signed-feed-"));
  tempDirs.push(dir);
  return dir;
}

afterEach(async () => {
  for (const dir of tempDirs.splice(0)) await rm(dir, { recursive: true, force: true });
});

describe("packaged builds require a signed feed (issue #4762)", () => {
  it("refuses the unsigned feed a mirror could serve and takes the one the release signed", async () => {
    const dir = await makeTempDir();
    const resourcesDir = join(dir, "resources");
    await mkdir(resourcesDir, { recursive: true });
    const { publicKey, privateKey } = generateKeyPairSync("ed25519");
    await writeFile(join(resourcesDir, "release-public-key.pem"), publicKey.export({ type: "spki", format: "pem" }).toString());
    const execPath = join(dir, "goat2-desktop");
    await writeFile(execPath, "binary-1.0.0");
    const fixture = makeSignedFixture(Buffer.from("signed-linux-release-payload"), {
      version: "1.2.0",
      fileName: "goat2-1.2.0-x64.AppImage",
      signWith: privateKey,
    });
    const make = (feed: Record<string, unknown>, label: string) =>
      createDesktopUpdaterBackend({
        appVersion: "1.0.0",
        isPackaged: true,
        isDevChannel: false,
        userDataDir: join(dir, label),
        execPath,
        resourcesPath: resourcesDir,
        packagedFeedBaseUrl: "https://updates.example.com/desktop",
        platform: "linux",
        arch: "x64",
        env: {},
        fetch: async (input) =>
          String(input).endsWith(".json")
            ? new Response(JSON.stringify(feed), { status: 200 })
            : fixture.fetch(input),
        runningWork: makeIdleWork(),
        ipcMain: new FakeIpcMain(),
        isTrustedInvoke: () => true,
        getBroadcastTargets: () => [],
        askInstall: async () => "now",
        openVerifiedArtifact: async () => "",
        quitApp: () => undefined,
        autoDownload: false,
      });
    const unsigned = make({ ...fixture.manifest }, "unsigned");
    try {
      await assert.rejects(() => unsigned.adapter.checkForUpdates(), /missing a required cryptographic signature/i);
    } finally {
      unsigned.dispose();
    }
    const fieldsWithoutSerial: Record<string, unknown> = {
      ...fixture.manifest,
      channel: "latest",
      expiresAt: new Date(Date.now() + 30 * 24 * 60 * 60 * 1000).toISOString(),
    };
    const signedWithoutSerial = {
      ...fieldsWithoutSerial,
      manifestSignature: sign(null, createCanonicalManifestPayload(fieldsWithoutSerial), privateKey).toString("base64"),
      manifestSignatureAlgorithm: "ed25519",
    };
    const noSerial = make(signedWithoutSerial, "no-serial");
    try {
      await assert.rejects(() => noSerial.adapter.checkForUpdates(), /serial/i);
    } finally {
      noSerial.dispose();
    }
    const fields: Record<string, unknown> = {
      ...fieldsWithoutSerial,
      serial: Math.floor(Date.now() / 1000),
    };
    const signedFeed = {
      ...fields,
      manifestSignature: sign(null, createCanonicalManifestPayload(fields), privateKey).toString("base64"),
      manifestSignatureAlgorithm: "ed25519",
    };
    const signed = make(signedFeed, "signed");
    try {
      await signed.adapter.checkForUpdates();
    } finally {
      signed.dispose();
    }
  });
});
