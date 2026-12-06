import { Linking } from "react-native";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

import {
  isAllowedInternalAppUrl,
  tryOpenExternalUrl,
  tryOpenInternalAppUrl,
  tryOpenWebLink,
} from "./openExternalUrl";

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

describe("tryOpenInternalAppUrl", () => {
  it("opens first-party goat2 app routes while rejecting external, opaque, and unsafe URLs", async () => {
    openURL.mockResolvedValue(undefined);
    const allowed = [
      "goat2://settings/usage?tab=limits",
      "goat2-dev://settings/usage?tab=limits",
      "goat2-preview://threads/env-1/t-1",
    ];
    for (const url of allowed) {
      expect(isAllowedInternalAppUrl(url)).toBe(true);
      await expect(tryOpenInternalAppUrl(url)).resolves.toBe(true);
      expect(openURL).toHaveBeenLastCalledWith(url);
    }
    expect(openURL).toHaveBeenCalledTimes(allowed.length);

    openURL.mockClear();
    const blocked = [
      "",
      "goat2://",
      "goat2:///",
      "goat2:settings/usage",
      "goat2://expo-development-client/?url=http://127.0.0.1:8081",
      "goat2://expo-sharing/file",
      "goat2://user:pass@settings/usage",
      "goat2://settings/../secret",
      "goat2://settings/usage\r\nX-Inject: 1",
      " https://example.com",
      "https://example.com/settings/usage",
      "http://127.0.0.1:8080/settings",
      "intent://scan/#Intent;scheme=zxing;end",
      "javascript:alert(1)",
      "evil://settings/usage",
      "mailto:user@example.com",
    ];
    for (const url of blocked) {
      expect(isAllowedInternalAppUrl(url)).toBe(false);
      await expect(tryOpenInternalAppUrl(url)).resolves.toBe(false);
    }
    expect(openURL).not.toHaveBeenCalled();

    // tryOpenExternalUrl remains strictly fail-closed for goat2:// URLs.
    await expect(tryOpenExternalUrl("goat2://settings/usage?tab=limits")).resolves.toBe(false);
    expect(openURL).not.toHaveBeenCalled();
  });
});
