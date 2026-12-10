import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import { HostProvider } from "../../../../host/HostProvider.tsx";
import type { HostClient } from "../../../../host/client.ts";
import { getRenderablePatch } from "../../../lib/diffRendering";
import { setWebLocaleForTest } from "../../../../i18n/index.ts";
import { V1Boundary } from "../../V1Boundary.tsx";
import { HunkActionsMenu } from "./HunkActionsMenu.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
vi.setConfig({ testTimeout: 90_000, expect: { poll: { timeout: 30_000 } } });

const PATCH = [
  "diff --git a/src/app.ts b/src/app.ts",
  "--- a/src/app.ts",
  "+++ b/src/app.ts",
  "@@ -1,3 +1,3 @@ export function main() {",
  " line1",
  "-line2",
  "+LINE2",
  " line3",
  "@@ -20,3 +20,4 @@ export function tail() {",
  " line20",
  "-line21",
  "+LINE21",
  "+added",
  " line22",
  "",
].join("\n");

for (const theme of ["light", "dark"] as const) {
  it(`${theme}: the hunk menu lists each hunk with Stage and a two-step Revert`, async () => {
    setWebLocaleForTest("en");
    await page.viewport(900, 600);
    document.documentElement.classList.toggle("dark", theme === "dark");
    document.documentElement.style.colorScheme = theme;
    const renderable = getRenderablePatch(PATCH, "hunk-menu-browser", { compactPartialHunkOffsets: true });
    if (renderable?.kind !== "files") throw new Error("patch did not parse");
    const gitApplyPatch = vi.fn(async () => ({ ok: true, value: { gitApplyPatch: { action: "stage", files: ["src/app.ts"] } } }));
    const client = { gitApplyPatch, setDocumentHidden: vi.fn() } as unknown as HostClient;
    const host = document.createElement("div");
    host.style.cssText = "width:640px;height:360px;padding:16px;display:flex;justify-content:flex-end;align-items:flex-start";
    document.body.append(host);
    const root = createRoot(host);
    try {
      await act(async () =>
        root.render(
          <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
            <V1Boundary>
              <HunkActionsMenu
                fileDiff={renderable.files[0]!}
                scope="uncommitted"
                threadId="t-1"
                cwd="/work/repo"
                exact
                onShowWhitespace={() => {}}
                onApplied={() => {}}
              />
            </V1Boundary>
          </HostProvider>,
        ),
      );
      await userEvent.click(page.getByRole("button", { name: "Hunk actions for src/app.ts" }));
      await expect.poll(() => document.querySelectorAll("[data-hunk-actions-row]").length).toBe(2);
      await userEvent.click(page.getByRole("button", { name: "Revert" }).first());
      await expect.poll(() => document.querySelector("[data-hunk-actions-confirm-revert]")).not.toBeNull();
      expect(gitApplyPatch).not.toHaveBeenCalled();
      await page.screenshot({ path: `../../../../../../../.vitest/hunk-actions-${theme}.png` });
    } finally {
      act(() => root.unmount());
      setWebLocaleForTest(null);
      host.remove();
    }
  });
}
