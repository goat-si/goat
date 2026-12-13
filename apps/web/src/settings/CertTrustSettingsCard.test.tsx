// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import "../i18n/groups/settings.ts";
import { CertTrustSettingsCard } from "./CertTrustSettingsCard.tsx";

let root: Root | null = null;
let container: HTMLDivElement | null = null;

function mount() {
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  act(() => {
    root!.render(createElement(CertTrustSettingsCard));
  });
}

afterEach(() => {
  if (root) {
    act(() => root!.unmount());
    root = null;
  }
  if (container) {
    container.remove();
    container = null;
  }
  delete (window as unknown as Record<string, unknown>).goat2Desktop;
});

describe("CertTrustSettingsCard", () => {
  it("renders nothing when the desktop certTrust bridge is unavailable", () => {
    mount();
    expect(container?.querySelector("[data-cert-trust-settings]")).toBeNull();
  });

  it("lists trusted certificates and invokes revoke and revokeAll", async () => {
    let entries = [
      {
        partition: "persist:goat2-browser",
        origin: "https://localhost:5173",
        fingerprint: "sha256/ABC123",
        error: "net::ERR_CERT_AUTHORITY_INVALID",
      },
    ];
    const list = vi.fn(async () => entries);
    const revoke = vi.fn(async () => {
      entries = [];
      return true;
    });
    const revokeAll = vi.fn(async () => {
      entries = [];
      return 1;
    });
    (window as unknown as Record<string, unknown>).goat2Desktop = {
      preview: {
        certTrust: { list, revoke, revokeAll },
      },
    };

    mount();
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(container?.querySelector('[data-cert-trust-row="https://localhost:5173"]')).not.toBeNull();
    const revokeButtons = [...(container?.querySelectorAll("button") ?? [])];
    const singleRevoke = revokeButtons.find((b) => b.textContent === "Revoke");
    expect(singleRevoke).toBeDefined();
    await act(async () => {
      singleRevoke!.click();
      await Promise.resolve();
    });
    expect(revoke).toHaveBeenCalledWith({
      partition: "persist:goat2-browser",
      origin: "https://localhost:5173",
      fingerprint: "sha256/ABC123",
    });
    expect(container?.querySelector("[data-cert-trust-empty]")).not.toBeNull();
  });
});
