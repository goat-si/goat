import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it } from "vitest";
import { page, userEvent } from "vitest/browser";
import { FakeHost } from "../../../host/fakeHost.ts";
import { demoWorld, withWorktreeCleanup } from "../../../host/demoWorld.ts";
import { HostClient } from "../../../host/client.ts";
import { memoryStorage } from "../../../host/outbox.ts";
import { WORKTREE_CLEANUP_OFF } from "@goat/contracts";
import { Goat2WorktreeCleanupPreviewPanel, installCleanupPort, installStorageCleanupSettingsWrite } from "./worktreeCleanup";
import { V1AppRootOverlay } from "./V1AppRootOverlay";

const output = "../../../../../../.vitest/";
(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

for (const theme of ["light", "dark"] as const) {
  for (const action of ["Clean up now", "Turn off"] as const) {
    it(`${theme}: ${action} uses the host and removes the panel`, async () => {
      await page.viewport(1000, 700);
      document.documentElement.classList.toggle("dark", theme === "dark");
      document.documentElement.style.colorScheme = theme;
      const fake = new FakeHost(withWorktreeCleanup(demoWorld(), true));
      const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
      installCleanupPort({ watch: (cb) => client.watchStorageCleanup(cb),
        respond: async (input) => { const r = await client.respondWorktreeCleanupPreview(input); if (!r.ok) throw new Error(r.error?.message); },
      });
      installStorageCleanupSettingsWrite(async (patch) => { const r = await client.updateStorageCleanupSettings(patch); if (!r.ok) throw new Error(r.error?.message); });
      const host = document.createElement("div");
      host.style.width = "800px";
      host.style.padding = "24px";
      host.style.background = theme === "dark" ? "#1a1a1a" : "#fff";
      document.body.append(host);
      const root = createRoot(host);
      try {
        await act(async () => root.render(<V1AppRootOverlay><Goat2WorktreeCleanupPreviewPanel /></V1AppRootOverlay>));
        await expect.poll(() => host.textContent).toContain("Cleanup starts when you confirm.");
        if (action === "Clean up now") await page.screenshot({ element: host, path: output + `panel-${theme}.png` });
        const button = [...host.querySelectorAll("button")].find((b) => b.textContent?.trim() === action);
        expect(button).toBeDefined();
        await userEvent.click(button!);
        await expect.poll(() => host.textContent).not.toContain("Worktree cleanup preview");
        const sent = fake.received as unknown as Array<Record<string, unknown>>;
        if (action === "Clean up now") expect(sent).toContainEqual(expect.objectContaining({ type: "respond_worktree_cleanup_preview", previewId: "preview-demo", response: "confirm" }));
        else expect(sent).toContainEqual(expect.objectContaining({ type: "update_settings", storageCleanup: WORKTREE_CLEANUP_OFF }));
      } finally {
        await act(async () => root.unmount());
        host.remove(); installStorageCleanupSettingsWrite(null); installCleanupPort(null); client.close();
        document.documentElement.classList.remove("dark");
        document.documentElement.style.colorScheme = "";
      }
    });
  }
}
