// @vitest-environment jsdom
// The phone's "+" sheet offers New chat and New terminal side by side. New chat starts in one tap; New terminal turns
// the same sheet into the terminal launcher, which owns the machine and folder choice.
import { act } from "react";
import { createRoot } from "react-dom/client";
import type { ReactNode } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vite-plus/test";

vi.mock("react-native", async () => {
  const doubles = await import("../terminal/rnDomTestDoubles.test-support");
  return { View: doubles.View, Pressable: doubles.Pressable };
});
vi.mock("../../components/ui/AppText", async () => ({ AppText: (await import("../terminal/rnDomTestDoubles.test-support")).Text }));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("../../components/ui/ModalSheet", () => ({
  ModalSheet: (props: { title: string; children?: ReactNode }) => <section aria-label={props.title}>{props.children}</section>,
}));
vi.mock("../../i18n/safeGT", async () => {
  const { gtStub } = await import("../terminal/rnDomTestDoubles.test-support");
  return { useSafeGT: () => gtStub };
});
vi.mock("../settings/appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => ({ themeVariables: {} }),
}));
vi.mock("../terminal/NewTerminalSheet", () => ({
  NewTerminalLauncher: (props: { onClose: () => void }) => (
    <div data-testid="terminal-launcher">
      <button type="button" data-testid="launcher-close" onClick={props.onClose} />
    </div>
  ),
}));

import { NewChatOrTerminalSheet } from "./NewChatOrTerminalSheet";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const onNewChat = vi.fn();
const onClose = vi.fn();
let container: HTMLDivElement;
let root: ReturnType<typeof createRoot>;
const byTestId = (id: string) => container.querySelector<HTMLButtonElement>("[data-testid=" + id + "]");
const render = () => act(() => root.render(<NewChatOrTerminalSheet onNewChat={onNewChat} onClose={onClose} />));

beforeEach(async () => {
  onNewChat.mockClear();
  onClose.mockClear();
  container = document.createElement("div");
  root = createRoot(container);
  await render();
});

afterEach(async () => {
  await act(() => root.unmount());
});

it("offers New chat and New terminal as two named choices", () => {
  expect(byTestId("new-sheet-chat")?.textContent).toContain("New chat");
  expect(byTestId("new-sheet-terminal")?.textContent).toContain("New terminal");
  expect(byTestId("terminal-launcher")).toBeNull();
});

it("New chat starts the chat in one tap", async () => {
  await act(() => byTestId("new-sheet-chat")?.click());
  expect(onClose).toHaveBeenCalledTimes(1);
  expect(onNewChat).toHaveBeenCalledTimes(1);
  expect(byTestId("terminal-launcher")).toBeNull();
});

it("New terminal turns the same sheet into the terminal launcher", async () => {
  await act(() => byTestId("new-sheet-terminal")?.click());
  expect(container.querySelector("section")?.getAttribute("aria-label")).toBe("New terminal");
  expect(byTestId("terminal-launcher")).not.toBeNull();
  expect(byTestId("new-sheet-chat")).toBeNull();
  expect(onClose).not.toHaveBeenCalled();
  expect(onNewChat).not.toHaveBeenCalled();
  await act(() => byTestId("launcher-close")?.click());
  expect(onClose).toHaveBeenCalledTimes(1);
});

