import { Schema } from "effect";
import { describe, expect, it } from "vite-plus/test";

import {
  PreviewAutomationLogsInput,
  PreviewAutomationStatus,
} from "./previewAutomation.ts";

const decodeAutomationStatus = Schema.decodeUnknownSync(PreviewAutomationStatus);
const { loadError: _addedLoadError, ...olderStatusFields } = PreviewAutomationStatus.fields;
const decodeOlderAutomationStatus = Schema.decodeUnknownSync(Schema.Struct(olderStatusFields));

describe("preview automation log bounds and status compatibility", () => {
  it("rejects invalid dates and unbounded log filters", () => {
    const decode = Schema.decodeUnknownSync(PreviewAutomationLogsInput);
    expect(decode({ since: "2024-02-29T23:00:00-02:00", limit: 100 }).limit).toBe(100);
    for (const invalid of [
      { since: "2026-02-31T00:00:00Z" },
      { since: "2025-02-29T00:00:00+02:00" },
      { limit: 0 },
      { limit: 101 },
      { status: 99 },
      { text: "x".repeat(257) },
      { consoleLevels: Array.from({ length: 21 }, () => "error") },
    ]) {
      expect(() => decode(invalid)).toThrow();
    }
  });

  it("carries loadError to current clients while older peers on either side still decode", () => {
    const base = {
      available: true,
      visible: false,
      tabId: "preview-t",
      url: "chrome-error://chromewebdata/",
      title: null,
      loading: false,
    };
    const loadError = {
      url: "https://localhost/",
      code: -202,
      description: "ERR_CERT_AUTHORITY_INVALID",
    };
    expect(decodeAutomationStatus(base)).toEqual(base);
    expect(decodeAutomationStatus({ ...base, loadError })).toEqual({ ...base, loadError });
    expect(decodeOlderAutomationStatus({ ...base, loadError })).toEqual(base);
    expect(() => decodeAutomationStatus({ ...base, loadError: { url: "x" } })).toThrow();
  });
});
