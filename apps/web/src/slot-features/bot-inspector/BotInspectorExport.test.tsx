// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { click, mountBotHome, setUpDom, tearDown, waitFor } from "../../bot-home/botHomeAppHarness.tsx";

// The harness mounts the app without its translation provider, which every dialog reads.
vi.mock("gt-react", async (original) => ({ ...await original<typeof import("gt-react")>(), useGT: () => (value: string) => value }));

vi.setConfig({ testTimeout: 30_000 });
beforeEach(setUpDom);
afterEach(tearDown);

it("exports the chat on screen from Settings, where a lone chat has no tab to right-click", async () => {
  const { container } = await mountBotHome();
  const q = (selector: string) => document.querySelector<HTMLElement>(selector);
  await waitFor(() => container.querySelector('[data-bot-inspector="reviewer"]'), "the inspector");
  await click(q('[data-inspector-tab="settings"]')!, "Settings");
  await click(q('[data-settings-row="export-chat"]')!, "Export chat");
  const save = await waitFor(() => q("[data-chat-export] [data-export-download]:not(:disabled)"), "the finished file");
  expect(save.textContent).toBe("Download .md");
});
