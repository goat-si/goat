import "./goatBotScreenTestHarness";
// The chat switcher (#4246) reads chat titles from the thread store.
vi.mock("../../state/entities", () => ({ useThreadShell: () => null }));
import { act } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vite-plus/test";

vi.mock("./useGoatBotSettingsSheet", () => ({ useGoatBotSettingsSheet: () => undefined }));
// The hero face loads Expo's native runtime, which cannot run under Vitest.
vi.mock("./GoatBotHeroFace", () => ({ GoatBotHeroFace: () => null }));

// Counts the renders of the chat's + while the person types; the real menu still renders inside.
const renders = vi.hoisted(() => ({ menu: 0 }));
vi.mock("./GoatBotComposerMenu", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./GoatBotComposerMenu")>();
  return {
    GoatBotComposerMenu: (props: Parameters<typeof actual.GoatBotComposerMenu>[0]) => {
      renders.menu += 1;
      return actual.GoatBotComposerMenu(props);
    },
  };
});

import { GoatBotScreen } from "./GoatBotScreen";
import {
  composer,
  list,
  render,
  screenSession,
  setupComposer,
  typeInto,
} from "./goatBotScreenTestHarness";

const ROUTINE = "Set up a routine: ";

beforeEach(() => {
  setupComposer();
  screenSession.rows = [];
  screenSession.environmentId = "env-studio";
  screenSession.threadId = "t-main";
  screenSession.draftScope = { owner: "hub/1", account: "phone", logicalBot: "origin/main" };
});

afterEach(() => {
  screenSession.draftScope = undefined;
  screenSession.environmentId = null;
  screenSession.threadId = null;
});

it("typing re-renders only the message box: the chat's + is not rendered again per keystroke", async () => {
  const view = await render(<GoatBotScreen visible />);
  try {
    await typeInto(view.container, "안");
    const menuBefore = renders.menu;
    const editorBefore = list.editorRender.mock.calls.length;
    for (const text of ["안녕", "안녕하", "안녕하세", "안녕하세요"]) {
      await typeInto(view.container, text);
    }
    // The box itself renders for each keystroke; the + stays as it was.
    expect(list.editorRender.mock.calls.length - editorBefore).toBeGreaterThanOrEqual(4);
    expect(renders.menu - menuBefore).toBe(0);
    expect(view.container.querySelector<HTMLInputElement>('[aria-label="Message GOAT Bot"]')?.value).toBe("안녕하세요");
  } finally {
    await view.unmount();
  }
});
