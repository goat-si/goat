import "./goatBotScreenTestHarness";
// The chat switcher (#4246) reads chat titles from the thread store.
vi.mock("../../state/entities", () => ({ useThreadShell: () => null }));
import { act } from "react";
import { expect, it, vi } from "vite-plus/test";

vi.mock("./useGoatBotSettingsSheet", () => ({ useGoatBotSettingsSheet: () => undefined }));

import { bot, render, screenSession, setupComposer } from "./goatBotScreenTestHarness";
import { GoatBotScreen } from "./GoatBotScreen";

vi.mock("./GoatBotHeroFace", () => ({ GoatBotHeroFace: () => null }));

const filler = "The build is green and the release notes are drafted for review. ".repeat(5);
// A status reply with two headings, long enough that it once got a document card of its own.
const report: typeof bot = {
  ...bot,
  id: "report",
  tone: "status",
  options: [],
  text: "## 잘 진행 중인 부분\n\n" + filler + "\n\n## 남은 일\n\n" + filler,
};

it("folds a long reply with headings in place, with no document card repeating it", async () => {
  expect(report.text.length).toBeGreaterThanOrEqual(650);
  setupComposer();
  screenSession.rows = [report];
  screenSession.taskChips = new Map();
  const view = await render(<GoatBotScreen visible />);
  const buttons = () =>
    [...view.container.querySelectorAll("button")].map((button) => button.getAttribute("aria-label"));
  try {
    // The reply folds in place with Show more; nothing under it repeats it as a document.
    expect(buttons()).toContain("Show more");
    expect(buttons().filter((label) => label?.startsWith("Open "))).toEqual([]);
    expect(view.container.textContent).not.toContain("2 sections");
    const more = [...view.container.querySelectorAll("button")].find(
      (button) => button.getAttribute("aria-label") === "Show more",
    );
    await act(async () => more?.click());
    expect(buttons()).toContain("Show less");
  } finally {
    await view.unmount();
  }
});
