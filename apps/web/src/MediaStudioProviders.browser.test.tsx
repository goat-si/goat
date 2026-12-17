import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import "./app.css";
import "./index.css";
import "./lift-entry.css";
import { MediaStudioMode } from "./slot-features/media-studio/MediaStudioMode.tsx";

// #6207: the Media Studio providers panel tells a missing CLI, a signed-out CLI and a signed-in CLI apart.
(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const CAPABILITIES = {
  models: [
    { provider: "codex_cli", modelId: "codex-cli-image", displayName: "Codex CLI Image", kind: "image", operations: ["generate_image", "edit_image"], configured: true, routeKind: "byos_cli", routeDetail: "codex CLI", maxReferenceImages: 4, supportsTransparentBackground: true, supportsMask: false, supportsSvg: false, supportsFirstFrame: false, supportsLastFrame: false, maxKeyframes: 0, supportsAudio: false, supportsVideoEdit: false, supportsVideoExtend: false, aspectRatios: ["1:1"], resolutions: [], durationsSeconds: [] },
  ],
  providers: [
    { provider: "codex_cli", displayName: "Codex (ChatGPT)", routeKind: "byos_cli", detected: true, enabled: true, ready: true, hasStoredKey: false, routeDetail: "codex CLI", cliAuth: "signed_in" },
    { provider: "antigravity_cli", displayName: "Antigravity (Gemini)", routeKind: "byos_cli", detected: false, enabled: true, ready: false, hasStoredKey: false, routeDetail: "agy CLI", cliAuth: "not_signed_in" },
    { provider: "grok_cli", displayName: "Grok", routeKind: "byos_cli", detected: false, enabled: true, ready: false, hasStoredKey: false, routeDetail: "grok CLI", cliAuth: "not_installed" },
    { provider: "openai", displayName: "OpenAI", routeKind: "byok", detected: true, enabled: true, ready: true, secretName: "OPENAI_API_KEY", hasStoredKey: true, routeDetail: "OPENAI_API_KEY" },
  ],
};

afterEach(() => {
  delete window.goat2Host;
  vi.restoreAllMocks();
});

describe("Media Studio providers panel, light and dark", () => {
  for (const theme of ["light", "dark"] as const) {
    it(`${theme}: subscription CLIs read not installed, not signed in and signed in`, async () => {
      await page.viewport(1280, 820);
      document.documentElement.classList.toggle("dark", theme === "dark");
      document.documentElement.style.colorScheme = theme;
      window.goat2Host = { wsUrl: "ws://127.0.0.1:41234/ws", token: "tok-visual" };
      vi.spyOn(globalThis, "fetch").mockImplementation(async (input) => {
        const body = String(input).endsWith("/api/media-gen/capabilities") ? CAPABILITIES : { items: [], total: 0 };
        return new Response(JSON.stringify(body), { status: 200, headers: { "Content-Type": "application/json" } });
      });
      const host = document.createElement("div");
      host.style.width = "1280px";
      host.style.height = "820px";
      host.style.display = "flex";
      document.body.append(host);
      const root = createRoot(host);
      try {
        await act(async () => {
          root.render(<MediaStudioMode top={null} rail={null} wrapSidebar={(c) => c} layout={{ railWidth: 44, titlebarInsetLeft: 0 }} openSettings={() => undefined} />);
        });
        await expect.poll(() => host.querySelector("[data-media-providers-toggle]")).not.toBeNull();
        await act(async () => {
          (host.querySelector("[data-media-providers-toggle]") as HTMLElement).click();
        });
        await expect.poll(() => host.querySelector('[data-media-provider-row="grok_cli"]')).not.toBeNull();
        const status = (provider: string) => host.querySelector(`[data-media-provider-row="${provider}"] .ms-prov-status`)?.textContent;
        expect(status("grok_cli")).toBe("Not installed · Local subscription");
        expect(status("antigravity_cli")).toBe("Not signed in · Local subscription");
        expect(status("codex_cli")).toBe("Signed in · Local subscription");
        const panel = host.querySelector("[data-media-providers-panel]") as HTMLElement;
        await page.screenshot({ element: panel, path: `../../../.vitest/media-studio-providers-cli-auth-${theme}.png` });
      } finally {
        await act(async () => root.unmount());
        host.remove();
      }
    });
  }
});
