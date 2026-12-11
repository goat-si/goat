import { describe, expect, it, vi } from "vitest";
import { toServerProvider, type Goat2ProviderEntry } from "./providerPort.ts";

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
}): Goat2ProviderEntry {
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

describe("v1 providerPort URL sanitization (P1-4)", () => {
  it("strips unsafe auth.action.url and setup.documentationUrl in toServerProvider", () => {
    const warnSpy = vi.spyOn(console, "warn").mockImplementation(() => {});
    try {
      for (const badUrl of UNSAFE_URLS) {
        const provider = toServerProvider(
          makeRawProvider({ actionUrl: badUrl, documentationUrl: badUrl }),
        );
        expect(provider.auth.action, `v1 action should be stripped for ${badUrl}`).toBeUndefined();
        expect(
          provider.setup?.documentationUrl,
          `v1 documentationUrl should be stripped for ${badUrl}`,
        ).toBeUndefined();
      }
    } finally {
      warnSpy.mockRestore();
    }
  });

  it("preserves safe http/https URLs in toServerProvider", () => {
    const provider = toServerProvider(
      makeRawProvider({
        actionUrl: "https://github.com/login/device",
        documentationUrl: "http://localhost:8080/docs/setup",
      }),
    );
    expect(provider.auth.action?.url).toBe("https://github.com/login/device");
    expect(provider.setup?.documentationUrl).toBe("http://localhost:8080/docs/setup");
  });
});
