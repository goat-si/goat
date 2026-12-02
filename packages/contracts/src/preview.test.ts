import { Schema } from "effect";
import { describe, expect, it } from "vite-plus/test";

import { EnvironmentId, ThreadId } from "./baseSchemas.ts";
import { PreviewOpenInput } from "./preview.ts";
import {
  PreviewAutomationHost,
  PreviewAutomationInvalidSelectorError,
  PreviewAutomationStatus,
  PreviewAutomationLogsInput,
  PreviewAutomationUploadInput,
} from "./previewAutomation.ts";
import { ProviderInstanceId } from "./providerInstance.ts";

const decodeAutomationHost = Schema.decodeUnknownSync(PreviewAutomationHost);
const decodeAutomationStatus = Schema.decodeUnknownSync(PreviewAutomationStatus);
// An older client's status schema, from before load errors.
const { loadError: _addedLoadError, ...olderStatusFields } = PreviewAutomationStatus.fields;
const decodeOlderAutomationStatus = Schema.decodeUnknownSync(Schema.Struct(olderStatusFields));

describe("PreviewAutomationLogsInput", () => {
  const decode = Schema.decodeUnknownSync(PreviewAutomationLogsInput);
  it("accepts combined filters and rejects unbounded inputs", () => {
    const input = {
      since: "2026-01-01T00:00:00Z",
      limit: 100,
      consoleLevels: ["warning", "error"],
      text: "failure",
      url: "/api",
      status: 503,
      failed: false,
      method: "POST",
      includeConsole: false,
    };
    expect(decode(input)).toEqual(input);
    expect(decode({ since: "2024-02-29T23:00:00-02:00" })).toEqual({
      since: "2024-02-29T23:00:00-02:00",
    });
    for (const invalid of [
      { since: "not a date" },
      { since: "2026-01-01" },
      { since: "2026-02-31T00:00:00Z" },
      { since: "2025-02-29T00:00:00+02:00" },
      { since: "2026-01-01T24:00:00Z" },
      { limit: 0 },
      { limit: 101 },
      { limit: 1.5 },
      { status: 99 },
      { status: 600 },
      { text: "x".repeat(257) },
      { consoleLevels: Array.from({ length: 21 }, () => "error") },
    ]) {
      expect(() => decode(invalid)).toThrow();
    }
  });
});

describe("PreviewOpenInput", () => {
  const decode = Schema.decodeUnknownSync(PreviewOpenInput);
  it("decodes a tab without zoom and appearance and rejects values the browser lacks", () => {
    expect(decode({ threadId: "thread-1", runtime: "server" })).toEqual({
      threadId: "thread-1",
      runtime: "server",
    });
    expect(decode({ threadId: "thread-1", zoomFactor: 1.25, colorScheme: "dark" })).toEqual({
      threadId: "thread-1",
      zoomFactor: 1.25,
      colorScheme: "dark",
    });
    expect(() => decode({ threadId: "thread-1", zoomFactor: 7 })).toThrow();
    expect(() => decode({ threadId: "thread-1", colorScheme: "sepia" })).toThrow();
  });
});
const decodeUploadInput = Schema.decodeUnknownSync(PreviewAutomationUploadInput);

describe("PreviewAutomationHost", () => {
  it("accepts legacy hosts and current operation advertisements", () => {
    expect(decodeAutomationHost({ clientId: "legacy", environmentId: "environment-1" })).toEqual({
      clientId: "legacy",
      environmentId: "environment-1",
    });
    expect(
      decodeAutomationHost({
        clientId: "current",
        environmentId: "environment-1",
        supportedOperations: ["status", "resize"],
      }).supportedOperations,
    ).toEqual(["status", "resize"]);
  });
});

describe("PreviewAutomationStatus", () => {
  it("carries a load error to current clients while older peers on either side still decode", () => {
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
    // An older server or desktop host sends no load error.
    expect(decodeAutomationStatus(base)).toEqual(base);
    expect(decodeAutomationStatus({ ...base, loadError })).toEqual({ ...base, loadError });
    expect(decodeOlderAutomationStatus({ ...base, loadError })).toEqual(base);
    expect(() => decodeAutomationStatus({ ...base, loadError: { url: "x" } })).toThrow();
  });
  it("accepts old hosts without viewport data and exposes it from current hosts", () => {
    const base = {
      available: true,
      visible: false,
      tabId: "preview-t",
      url: "https://example.com",
      title: "Example",
      loading: false,
    };
    expect(decodeAutomationStatus(base)).toEqual(base);
    expect(
      decodeAutomationStatus({
        ...base,
        viewportSetting: { _tag: "preset", presetId: "pixel-8", width: 412, height: 915 },
        viewport: { width: 412, height: 915 },
      }).viewport,
    ).toEqual({ width: 412, height: 915 });
  });
});

describe("PreviewAutomationUploadInput", () => {
  it("keeps trailing whitespace in upload paths", () => {
    expect(decodeUploadInput({ paths: ["/tmp/t3-upload/report.txt "] }).paths).toEqual([
      "/tmp/t3-upload/report.txt ",
    ]);
    expect(() => decodeUploadInput({ paths: [""] })).toThrow();
  });
});

describe("PreviewAutomationInvalidSelectorError", () => {
  const invalidSelector = (selectorKind: "locator" | "selector") =>
    new PreviewAutomationInvalidSelectorError({
      operation: "click",
      environmentId: EnvironmentId.make("environment-1"),
      threadId: ThreadId.make("thread-1"),
      providerSessionId: "session-1",
      providerInstanceId: ProviderInstanceId.make("claude"),
      clientId: "desktop",
      connectionId: "connection-1",
      requestId: "request-1",
      timeoutMs: 15_000,
      remoteTag: "Error",
      remoteMessageLength: 0,
      cause: null,
      selectorKind,
      selectorLength: 42,
    });

  it("tells agents which locator forms are accepted and where CSS goes", () => {
    const { message } = invalidSelector("locator");
    expect(message).toContain("aria-ref=");
    expect(message).toMatch(/role/);
    expect(message).toMatch(/text/);
    expect(message).toMatch(/CSS[^.]*\bselector\b/);
  });

  it("points an invalid CSS selector at the locator alternative", () => {
    const { message } = invalidSelector("selector");
    expect(message).toMatch(/CSS/);
    expect(message).toMatch(/\blocator\b/);
    expect(message).toContain("aria-ref=");
  });
});
