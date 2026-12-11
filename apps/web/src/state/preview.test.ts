// @vitest-environment jsdom
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import { afterEach, describe, expect, it, vi } from "vitest";
import { selectThreadRightPanelState, useRightPanelStore } from "../rightPanelStore";
import { readGoat2ThreadBrowser, useGoat2BrowserTabsStore } from "../previewStateStore";
import { previewEnvironment } from "./preview";

const envId = EnvironmentId.make("goat2-local");
const threadId = ThreadId.make("t-preview-open");

afterEach(() => {
  useRightPanelStore.setState({ byThreadKey: {}, closeRevisionByThreadKey: {} });
  useGoat2BrowserTabsStore.setState({ byThreadKey: {} });
  delete (window as { goat2Desktop?: unknown }).goat2Desktop;
  vi.restoreAllMocks();
});

describe("previewEnvironment.open seam (FA-P1-5)", () => {
  it("opens a right-panel Browser tab when GOAT 2 desktop preview bridge is active", async () => {
    window.goat2Desktop = {
      platform: "darwin",
      revealWindow: async () => {},
      setNotificationBadge: async () => {},
      preview: {} as never,
    };

    const result = await (previewEnvironment.open.run as unknown as (input: Parameters<typeof previewEnvironment.open.run>[1]) => ReturnType<typeof previewEnvironment.open.run>)({
      environmentId: envId,
      input: { threadId, url: "https://docs.example.test/guide" },
    });

    expect(result._tag).toBe("Success");
    const ref = { environmentId: envId, threadId };
    const panel = selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref);
    expect(panel.isOpen).toBe(true);
    const tabs = Object.values(readGoat2ThreadBrowser(ref).tabs);
    expect(tabs).toHaveLength(1);
    expect(tabs[0]?.url).toBe("https://docs.example.test/guide");
  });

  it("fails cleanly with BrowserPreviewUnavailableError for unsafe schemes or non-desktop web mode", async () => {
    const noDesktop = await (previewEnvironment.open.run as unknown as (input: Parameters<typeof previewEnvironment.open.run>[1]) => ReturnType<typeof previewEnvironment.open.run>)({
      environmentId: envId,
      input: { threadId, url: "https://docs.example.test/guide" },
    });
    expect(noDesktop._tag).toBe("Failure");

    window.goat2Desktop = {
      platform: "darwin",
      revealWindow: async () => {},
      setNotificationBadge: async () => {},
      preview: {} as never,
    };
    const badScheme = await (previewEnvironment.open.run as unknown as (input: Parameters<typeof previewEnvironment.open.run>[1]) => ReturnType<typeof previewEnvironment.open.run>)({
      environmentId: envId,
      input: { threadId, url: "javascript:alert(1)" },
    });
    expect(badScheme._tag).toBe("Failure");
  });
});
