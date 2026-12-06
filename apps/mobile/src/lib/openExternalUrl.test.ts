import { Linking } from "react-native";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

import { tryOpenExternalUrl, tryOpenWebLink } from "./openExternalUrl";

vi.mock("react-native", () => ({
  Linking: { openURL: vi.fn() },
}));

const openURL = vi.mocked(Linking.openURL);

beforeEach(() => {
  vi.clearAllMocks();
});

afterEach(() => {
  vi.restoreAllMocks();
});

describe("tryOpenExternalUrl", () => {
  it("keeps provider sign-in URLs unchanged and out of failure logs", async () => {
    const url =
      "https://accounts.google.com/o/oauth2/v2/auth?state=private-state&code_challenge=private-challenge&redirect_uri=http%3A%2F%2F127.0.0.1%3A43123%2F";
    openURL.mockRejectedValue(new Error(`Cannot open ${url}`));
    const consoleError = vi.spyOn(console, "error").mockImplementation(() => undefined);

    await expect(tryOpenExternalUrl(url, "provider-auth")).resolves.toBe(false);

    expect(openURL).toHaveBeenCalledWith(url);
    const diagnostics = JSON.stringify(consoleError.mock.calls);
    expect(diagnostics).toContain("accounts.google.com");
    expect(diagnostics).not.toContain("private-state");
    expect(diagnostics).not.toContain("private-challenge");
    expect(diagnostics).not.toContain("43123");
  });

  it("opens legitimate https and http URLs unchanged", async () => {
    openURL.mockResolvedValue(undefined);
    const allowed = [
      "https://github.com/owner/repo/pull/42",
      "HTTP://127.0.0.1:43123/api/assets/tok/index.html",
      "http://localhost:8080/callback",
    ];
    for (const url of allowed) {
      await expect(tryOpenExternalUrl(url, "pull-request")).resolves.toBe(true);
      expect(openURL).toHaveBeenLastCalledWith(url);
    }
    expect(openURL).toHaveBeenCalledTimes(allowed.length);
  });

  it("blocks disallowed schemes, custom OS URIs, mailto by default, and malformed URLs fail-closed", async () => {
    openURL.mockResolvedValue(undefined);
    const blocked = [
      "javascript:alert(1)",
      "JAVASCRIPT:void(0)",
      "file:///etc/passwd",
      "data:text/html,<script>alert(1)</script>",
      "tel:+15551234567",
      "sms:+15551234567",
      "itms-services://?action=download-manifest&url=https://evil.example/app.plist",
      "intent://scan/#Intent;scheme=zxing;package=com.example;end",
      "shortcuts://run-shortcut?name=exfil",
      "facetime:victim@example.com",
      "goat2://settings/usage",
      "mailto:user@example.com",
      "ftp://example.com/file",
      "blob:https://example.com/123",
      "http:example.com",
      "https://user:pass@example.com/secret",
      "https://example.com/\r\nX-Injected: 1",
      " https://example.com/leading-space",
      "/relative/path",
      "",
    ];
    for (const url of blocked) {
      await expect(tryOpenExternalUrl(url, "markdown-link")).resolves.toBe(false);
    }
    expect(openURL).not.toHaveBeenCalled();
  });

  it("allows mailto only when explicitly opted in by the caller", async () => {
    openURL.mockResolvedValue(undefined);
    await expect(tryOpenExternalUrl("mailto:support@example.com", "external-link")).resolves.toBe(
      false,
    );
    expect(openURL).not.toHaveBeenCalled();

    await expect(
      tryOpenExternalUrl("mailto:support@example.com", "external-link", { allowMailto: true }),
    ).resolves.toBe(true);
    expect(openURL).toHaveBeenCalledWith("mailto:support@example.com");

    await expect(
      tryOpenExternalUrl("mailto:", "external-link", { allowMailto: true }),
    ).resolves.toBe(false);
    await expect(
      tryOpenExternalUrl("tel:+15551234567", "external-link", { allowMailto: true }),
    ).resolves.toBe(false);
    expect(openURL).toHaveBeenCalledTimes(1);
  });
});

describe("tryOpenWebLink", () => {
  it("opens https, http, and mailto links only and rejects tel and custom schemes", async () => {
    openURL.mockResolvedValue(undefined);
    for (const url of ["https://example.com/a", "HTTP://example.com", "mailto:a@example.com"]) {
      await expect(tryOpenWebLink(url, "pull-request")).resolves.toBe(true);
    }
    for (const url of [
      "tel:+15551234567",
      "sms:+15551234567",
      "javascript:alert(1)",
      "file:///etc/passwd",
      "data:text/html,hi",
      "itms-services://?action=download-manifest",
      "otherapp://open",
      "intent://x#Intent;end",
      "/owner/repo",
      "",
    ]) {
      await expect(tryOpenWebLink(url, "pull-request")).resolves.toBe(false);
    }
    expect(openURL).toHaveBeenCalledTimes(3);
  });
});
