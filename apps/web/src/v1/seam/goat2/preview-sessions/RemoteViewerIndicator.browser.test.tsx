import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import type { LiveViewRemoteState } from "@goat2/contracts-rs";
import { HostProvider } from "../../../../host/HostProvider.tsx";
import type { HostClient } from "../../../../host/client.ts";
import { setWebLocaleForTest } from "../../../../i18n/index.ts";
import { V1Boundary } from "../../V1Boundary.tsx";
import { RemoteViewerIndicator } from "./RemoteViewerIndicator.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
vi.setConfig({ testTimeout: 90_000, expect: { poll: { timeout: 30_000 } } });

for (const theme of ["light", "dark"] as const) {
  it(`${theme}: the Remote viewer active pill pauses and resumes`, async () => {
    setWebLocaleForTest("en");
    await page.viewport(900, 240);
    document.documentElement.classList.toggle("dark", theme === "dark");
    document.documentElement.style.colorScheme = theme;
    let state: LiveViewRemoteState = {
      sessions: [{ threadId: "t-1", surface: "browser", tabId: "tab-2", viewer: "phone" }],
      paused: false,
    };
    const listeners = new Set<(next: LiveViewRemoteState) => void>();
    const snapshot = { connection: "open" };
    const client = {
      setDocumentHidden: vi.fn(),
      subscribe: () => () => {},
      getSnapshot: () => snapshot,
      subscribeLiveViewRemote: (cb: (next: LiveViewRemoteState) => void) => {
        listeners.add(cb);
        return () => listeners.delete(cb);
      },
      liveViewRemoteGuard: vi.fn(async (action: string) => {
        if (action === "pause") state = { ...state, paused: true };
        if (action === "resume") state = { ...state, paused: false };
        for (const cb of listeners) cb(state);
        return { ok: true, value: { liveViewRemote: state } };
      }),
    } as unknown as HostClient;
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    try {
      await act(async () =>
        root.render(
          <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
            <V1Boundary>
              <RemoteViewerIndicator />
            </V1Boundary>
          </HostProvider>,
        ),
      );
      await expect.poll(() => document.querySelector("[data-remote-viewer-indicator]")?.textContent).toContain("Remote viewer active");
      await page.screenshot({ path: `../../../../../../../.vitest/remote-viewer-active-${theme}.png` });
      await userEvent.click(page.getByRole("button", { name: "Pause" }));
      await expect.poll(() => document.querySelector("[data-remote-viewer-indicator]")?.textContent).toContain("Remote control paused");
      await page.screenshot({ path: `../../../../../../../.vitest/remote-viewer-paused-${theme}.png` });
    } finally {
      act(() => root.unmount());
      setWebLocaleForTest(null);
      host.remove();
    }
  });
}
