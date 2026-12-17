// @vitest-environment jsdom
// #6207: a subscription CLI row tells "Not installed", "Not signed in" and "Signed in" apart.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import type { MediaProviderStatus } from "@goat2/client";
import { MediaProvidersPanel } from "./MediaProvidersPanel.tsx";
import type { MediaStudioController } from "./useMediaStudioController.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

function cli(provider: string, displayName: string, extra: Partial<MediaProviderStatus>): MediaProviderStatus {
  return { provider, displayName, routeKind: "byos_cli", detected: false, enabled: true, ready: false, hasStoredKey: false, ...extra };
}

let cleanup = () => {};
afterEach(() => cleanup());

function statusOf(host: HTMLElement, provider: string): string {
  return host.querySelector(`[data-media-provider-row="${provider}"] .ms-prov-status`)?.textContent ?? "";
}

it("labels missing, signed-out and signed-in CLIs from the host's cliAuth, and falls back to detected", () => {
  const providers = [
    cli("grok_cli", "Grok", { cliAuth: "not_installed" }),
    cli("codex_cli", "Codex (ChatGPT)", { cliAuth: "not_signed_in" }),
    cli("antigravity_cli", "Antigravity (Gemini)", { cliAuth: "signed_in", detected: true, ready: true }),
    // A host older than cliAuth: detected alone.
    cli("old_cli", "Older host CLI", { detected: true, ready: true }),
  ];
  const studio = { providers } as unknown as MediaStudioController;
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  act(() => root.render(createElement(MediaProvidersPanel, { studio, onClose: () => {} })));
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  expect(statusOf(host, "grok_cli")).toBe("Not installed · Local subscription");
  expect(statusOf(host, "codex_cli")).toBe("Not signed in · Local subscription");
  expect(statusOf(host, "antigravity_cli")).toBe("Signed in · Local subscription");
  expect(statusOf(host, "old_cli")).toBe("Signed in · Local subscription");
});
