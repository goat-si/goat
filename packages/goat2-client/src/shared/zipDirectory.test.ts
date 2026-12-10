import { describe, expect, it } from "vitest";
import { checkZipDirectory } from "./zipDirectory.ts";

describe("checkZipDirectory", () => {
  it("accepts an empty archive", () => {
    const bytes = new ArrayBuffer(22);
    new DataView(bytes).setUint32(0, 0x06054b50, true);
    expect(() => checkZipDirectory(bytes)).not.toThrow();
  });

  it("rejects non-ZIP data and an excessive declared entry count", () => {
    expect(() => checkZipDirectory(new ArrayBuffer(22))).toThrow(
      "This is not a readable ZIP archive.",
    );
    const bytes = new ArrayBuffer(22);
    const view = new DataView(bytes);
    view.setUint32(0, 0x06054b50, true);
    view.setUint16(10, 2, true);
    expect(() => checkZipDirectory(bytes, 1)).toThrow(
      "This archive contains more than 2,048 entries.",
    );
  });
});
