import { describe, expect, it, vi } from "vitest";
import { sanitizeProviderEntry } from "./sanitize.ts";
import { openUrl } from "./ProviderDetail.tsx";

const UNSAFE_URLS = [
  "javascript:alert(1)",
  "JAVASCRIPT:alert(1)",
  "java\tscript:alert(1)",
  "data:text/html,<script>alert(1)</script>",
  "file:///etc/passwd",
  "tel:123",
  "https://user:pass@evil.example/auth",
  "https://user@evil.example/auth",
  "https://example.com/path\r\nInjected: 1",
  "https://example.com/with space",
];

function makeRawProvider(overrides: {
  actionUrl?: string;
  documentationUrl?: string;
}) {
  return {
    instanceId: "acp-demo",
    driver: "acpRegistry",
    enabled: true,
    setup: {
      canAuthenticate: true,
      canInstall: true,
      ...(overrides.documentationUrl !== undefined
        ? { documentationUrl: overrides.documentationUrl }
        : {}),
    },
    probe: {
      installed: true,
      version: "1.0.0",
      status: "ready",
      checkedAt: "2026-12-06T00:00:00Z",
      auth: {
        status: "unauthenticated",
        ...(overrides.actionUrl !== undefined
          ? {
              action: {
                elicitationId: "elicit-1",
                url: overrides.actionUrl,
                message: "Sign in to continue",
              },
            }
          : {}),
      },
      models: [],
    },
  };
}

describe("provider URL ingestion sanitization (P1-4)", () => {
  it("strips unsafe auth.action.url and setup.documentationUrl in sanitizeProviderEntry", () => {
    const warnSpy = vi.spyOn(console, "warn").mockImplementation(() => {});
    try {
      for (const badUrl of UNSAFE_URLS) {
        const entry = sanitizeProviderEntry(
          makeRawProvider({ actionUrl: badUrl, documentationUrl: badUrl }),
        );
        expect(entry).not.toBeNull();
        expect(entry?.probe.auth.action, `action should be stripped for ${badUrl}`).toBeUndefined();
        expect(
          entry?.setup?.documentationUrl,
          `documentationUrl should be stripped for ${badUrl}`,
        ).toBeUndefined();
      }
    } finally {
      warnSpy.mockRestore();
    }
  });

  it("preserves safe http/https URLs in sanitizeProviderEntry", () => {
    const entry = sanitizeProviderEntry(
      makeRawProvider({
        actionUrl: "https://github.com/login/device",
        documentationUrl: "http://localhost:8080/docs/setup",
      }),
    );
    expect(entry?.probe.auth.action?.url).toBe("https://github.com/login/device");
    expect(entry?.setup?.documentationUrl).toBe("http://localhost:8080/docs/setup");
  });

  it("blocks unsafe URLs in ProviderDetail openUrl while opening safe http(s) URLs", () => {
    const openSpy = vi.fn();
    const originalWindow = globalThis.window;
    Object.defineProperty(globalThis, "window", {
      configurable: true,
      value: { open: openSpy },
    });
    try {
      for (const badUrl of UNSAFE_URLS) {
        openUrl(badUrl);
      }
      expect(openSpy).not.toHaveBeenCalled();

      openUrl("https://github.com/goat-si/goat");
      expect(openSpy).toHaveBeenCalledTimes(1);
      expect(openSpy).toHaveBeenCalledWith(
        "https://github.com/goat-si/goat",
        "_blank",
        "noopener,noreferrer",
      );
    } finally {
      Object.defineProperty(globalThis, "window", {
        configurable: true,
        value: originalWindow,
      });
    }
  });
});
