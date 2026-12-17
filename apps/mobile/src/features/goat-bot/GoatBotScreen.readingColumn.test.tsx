import "./goatBotScreenTestHarness";
// The chat switcher (#4246) reads chat titles from the thread store.
vi.mock("../../state/entities", () => ({ useThreadShell: () => null }));
import { act } from "react";
import { expect, it, vi } from "vite-plus/test";

vi.mock("./useGoatBotSettingsSheet", () => ({ useGoatBotSettingsSheet: () => undefined }));
vi.mock("./GoatBotHeroFace", () => ({ GoatBotHeroFace: () => null }));

import { bot, layouts, render, screenSession, setupComposer, typeInto } from "./goatBotScreenTestHarness";
import { GoatBotScreen } from "./GoatBotScreen";

it("keeps the chat in the 760 reading column on a wide pane, full width on a phone, without remounting the composer", async () => {
  setupComposer();
  screenSession.rows = [bot];
  const view = await render(<GoatBotScreen visible />);
  const feedStyle = () =>
    JSON.parse(view.container.querySelector('[data-testid="goat-bot-feed"]')?.getAttribute("data-style") ?? "null") as unknown[];
  const flat = () => Object.assign({}, ...feedStyle().flat().filter(Boolean)) as Record<string, unknown>;
  const layout = (width: number) =>
    act(async () => (layouts.get("goat-bot-kav") as unknown as (event: unknown) => void)({ nativeEvent: { layout: { width, height: 900 } } }));
  try {
    const input = () => view.container.querySelector<HTMLInputElement>('[aria-label="Message GOAT Bot"]');
    await typeInto(view.container, "초안 draft");
    const before = input();
    expect(before?.value).toBe("초안 draft");
    // A 13-inch iPad's detail in landscape.
    await layout(986);
    expect(flat()).toMatchObject({ flex: 1, width: 760, alignSelf: "center" });
    // A phone: the feed keeps the full width.
    await layout(390);
    expect(flat()).toEqual({ flex: 1 });
    await layout(986);
    // Rotating or resizing changes styles only: the same message box keeps the unsent draft.
    expect(input()).toBe(before);
    expect(input()?.value).toBe("초안 draft");
  } finally {
    await view.unmount();
  }
});
