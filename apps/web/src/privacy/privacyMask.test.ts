// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";
import { findPrivacyMaskSpans } from "./privacyMaskPatterns.ts";
import {
  getPrivacyMaskEnabled,
  PRIVACY_MASK_STORAGE_KEY,
  setPrivacyMaskEnabled,
  togglePrivacyMask,
} from "./privacyMaskStore.ts";
import {
  isCssHighlightSupported,
  mountPrivacyMask,
} from "./privacyMaskController.ts";

describe("privacyMaskPatterns", () => {
  it("masks emails, home directory paths, API tokens/keys, and IPv4 / private hostnames", () => {
    const sample = [
      "Contact alice.dev@example-corp.io for logs.",
      "Path: /Users/alice/projects/goat/.env and /home/deploy/app and C:\\Users\\Alice\\keys and ~/.ssh/id_ed25519",
      "Token: sk-proj-1234567890abcdef9876 and ghp_1234567890abcdefghij432100",
      "Hosts: 192.168.1.42:8080, prod-db.internal, laptop.tail1234.ts.net, ssh alice@bastion.corp",
    ].join("\n");

    const spans = findPrivacyMaskSpans(sample);
    const matched = spans.map((span) => sample.slice(span.start, span.end));

    expect(matched).toContain("alice.dev@example-corp.io");
    expect(matched).toContain("/Users/alice/projects/goat/.env");
    expect(matched).toContain("/home/deploy/app");
    expect(matched).toContain("C:\\Users\\Alice\\keys");
    expect(matched).toContain("~/.ssh/id_ed25519");
    expect(matched).toContain("sk-proj-1234567890abcdef9876");
    expect(matched).toContain("ghp_1234567890abcdefghij432100");
    expect(matched).toContain("192.168.1.42:8080");
    expect(matched).toContain("prod-db.internal");
    expect(matched).toContain("laptop.tail1234.ts.net");
    expect(matched).toContain("alice@bastion.corp");
  });

  it("avoids false positives on scoped npm packages, version numbers, invalid IPv4 octets, and bare tilde", () => {
    const benign = "Install @goat2/secret-redaction v1.2.3.4 (not 999.1.2.3) or check ~/ in docs.";
    const spans = findPrivacyMaskSpans(benign);
    expect(spans).toEqual([]);
  });
});

describe("privacyMaskStore & jsdom graceful no-op controller", () => {
  afterEach(() => {
    setPrivacyMaskEnabled(false);
    window.localStorage.clear();
    document.body.innerHTML = "";
    delete document.documentElement.dataset.privacyMask;
  });

  it("persists privacy mask preference to localStorage and syncs via togglePrivacyMask", () => {
    expect(getPrivacyMaskEnabled()).toBe(false);
    expect(togglePrivacyMask()).toBe(true);
    expect(window.localStorage.getItem(PRIVACY_MASK_STORAGE_KEY)).toBe("true");
    expect(getPrivacyMaskEnabled()).toBe(true);

    expect(togglePrivacyMask()).toBe(false);
    expect(window.localStorage.getItem(PRIVACY_MASK_STORAGE_KEY)).toBe("false");
    expect(getPrivacyMaskEnabled()).toBe(false);
  });

  it("gracefully no-ops in jsdom without CSS.highlights and never mutates DOM text nodes", async () => {
    expect(isCssHighlightSupported()).toBe(false);
    const node = document.createElement("p");
    const original = "Email alice@example.com with sk-proj-1234567890abcdef9876 at /Users/alice/app";
    node.textContent = original;
    document.body.appendChild(node);

    const unmount = mountPrivacyMask(document.body);
    setPrivacyMaskEnabled(true);

    expect(document.documentElement.dataset.privacyMask).toBe("true");
    expect(node.textContent).toBe(original);

    unmount();
    expect(document.documentElement.dataset.privacyMask).toBeUndefined();
  });
});
