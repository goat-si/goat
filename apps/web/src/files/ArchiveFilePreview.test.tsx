import JSZip from "jszip";
import { describe, expect, it } from "vitest";
import { inspectZipArrayBuffer, readZipEntryTextBounded } from "./ArchiveFilePreview.tsx";

async function makeZipBuffer(files: Record<string, string | Uint8Array>, compression: "STORE" | "DEFLATE" = "DEFLATE"): Promise<ArrayBuffer> {
  const zip = new JSZip();
  for (const [name, content] of Object.entries(files)) {
    zip.file(name, content);
  }
  return await zip.generateAsync({ type: "arraybuffer", compression });
}

describe("ArchiveFilePreview safe ZIP inspection", () => {
  it("builds a tree for valid ZIPs and reads text entries via bounded stream", async () => {
    const buf = await makeZipBuffer({
      "src/app.ts": "export const hello = 'world';\n",
      "README.md": "# Project\nSafe archive.\n",
      "nested/inner.zip": "PK\x03\x04fake",
      "assets/bin.dat": new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x00, 0x01, 0x02]),
    });

    const loaded = await inspectZipArrayBuffer(buf);
    expect(loaded.fileCount).toBe(4);
    expect(loaded.entries.map((e) => e.path)).toContain("src/app.ts");

    const appEntry = loaded.entries.find((e) => e.path === "src/app.ts");
    expect(appEntry).toBeDefined();
    const read = await readZipEntryTextBounded(loaded, appEntry!);
    expect(read).toEqual({
      ok: true,
      text: "export const hello = 'world';\n",
      truncated: false,
    });

    const nestedEntry = loaded.entries.find((e) => e.path === "nested/inner.zip");
    expect(nestedEntry?.isNestedArchive).toBe(true);
    const nestedRead = await readZipEntryTextBounded(loaded, nestedEntry!);
    expect(nestedRead.ok).toBe(false);

    const binEntry = loaded.entries.find((e) => e.path === "assets/bin.dat");
    expect(binEntry).toBeDefined();
    const binRead = await readZipEntryTextBounded(loaded, binEntry!);
    expect(binRead.ok).toBe(false);
  });

  it("blocks zip-slip traversal paths before inspecting archive", async () => {
    const buf = await makeZipBuffer({ "safe.txt": "ok" }, "STORE");
    const bytes = new Uint8Array(buf);
    const latin = new TextDecoder("latin1").decode(bytes);
    const evil = new TextEncoder().encode("../x.txt");
    for (const match of latin.matchAll(/safe\.txt/g)) {
      bytes.set(evil, match.index);
    }
    await expect(inspectZipArrayBuffer(bytes.buffer)).rejects.toThrow();
  });

  it("blocks high compression ratio zip bombs", async () => {
    const zip = new JSZip();
    zip.file("bomb.txt", "A".repeat(300 * 1024));
    const buf = await zip.generateAsync({
      type: "arraybuffer",
      compression: "DEFLATE",
      compressionOptions: { level: 9 },
    });
    await expect(inspectZipArrayBuffer(buf)).rejects.toThrow();
  });
});
