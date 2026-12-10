// @vitest-environment jsdom
// The phone's "+" sheet offers New chat and New terminal side by side: New chat starts in one tap, New terminal opens
// its machine and folder (already filled in) and starts with one more.
import { act } from "react";
import { createRoot } from "react-dom/client";
import type { ReactNode } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({ openTerminalInThread: vi.fn(), empty: false, create: vi.fn() }));

vi.mock("react-native", async () => {
  const doubles = await import("../terminal/rnDomTestDoubles.test-support");
  return {
    View: doubles.View,
    ScrollView: doubles.ScrollView,
    Pressable: doubles.Pressable,
    TextInput: (props: { testID?: string; value?: string }) => <input data-testid={props.testID} value={props.value} readOnly />,
  };
});
vi.mock("../../components/ui/AppText", async () => ({ AppText: (await import("../terminal/rnDomTestDoubles.test-support")).Text }));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("../../components/ui/Button", () => ({
  Button: (props: { label: string; disabled?: boolean; onPress: () => void }) => (
    <button type="button" data-button={props.label} disabled={props.disabled} onClick={props.onPress}>
      {props.label}
    </button>
  ),
}));
vi.mock("../../components/ui/Sheet", () => ({
  Sheet: (props: { title: string; children?: ReactNode }) => <section aria-label={props.title}>{props.children}</section>,
}));
vi.mock("../../i18n/safeGT", async () => {
  const { gtStub } = await import("../terminal/rnDomTestDoubles.test-support");
  return { useSafeGT: () => gtStub };
});
vi.mock("@react-navigation/native", () => ({ useNavigation: () => ({ navigate: vi.fn() }) }));
vi.mock("../../state/session", () => ({ readEnvironmentScope: () => true }));
vi.mock("../../state/workspace", () => ({
  useWorkspaceEnvironments: () => [
    { environmentId: "env-1", environmentLabel: "Studio", isEnabled: true, connectionState: "connected" },
  ],
}));
vi.mock("../../state/entities", () => ({
  useEnvironmentServerConfig: () => null,
  useThreadShells: () => mocks.empty ? [] : [
    { environmentId: "env-1", id: "thread-1", projectId: "p1", worktreePath: null, updatedAt: "2026-12-10T10:00:00Z" },
  ],
  useProjects: () => [{ environmentId: "env-1", id: "p1", workspaceRoot: "/work/app" }],
}));
vi.mock("../../state/use-atom-command", () => ({ useAtomCommand: () => mocks.create }));
vi.mock("../../state/threads", () => ({ threadEnvironment: { create: {} } }));
vi.mock("../../lib/uuid", () => ({ uuidv4: () => "new-id" }));
vi.mock("../../lib/modelOptions", () => ({
  buildModelOptions: () => [],
  resolveNewTaskModelSelection: () => ({ instanceId: "provider", model: "model" }),
}));
vi.mock("../settings/appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => ({ themeVariables: {} }),
}));
vi.mock("../terminal/openThreadTerminal", () => ({ openTerminalInThread: mocks.openTerminalInThread }));
vi.mock("../terminal/useTerminalSummariesAcross", () => ({ useTerminalSummariesAcross: () => [] }));

import { NewChatOrTerminalSheet } from "./NewChatOrTerminalSheet";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const onNewChat = vi.fn();
const onClose = vi.fn();
let container: HTMLDivElement;
let root: ReturnType<typeof createRoot>;
const byTestId = (id: string) => container.querySelector<HTMLButtonElement>("[data-testid=" + id + "]");

beforeEach(async () => {
  mocks.empty = false;
  onNewChat.mockClear();
  onClose.mockClear();
  mocks.openTerminalInThread.mockClear();
  mocks.create.mockReset().mockResolvedValue({ _tag: "Success", value: { threadId: "created-thread" } });
  container = document.createElement("div");
  root = createRoot(container);
  await act(() => root.render(<NewChatOrTerminalSheet onNewChat={onNewChat} onClose={onClose} />));
});

it("creates a backing chat for an empty machine before opening a terminal", async () => {
  mocks.empty = true;
  await act(() => root.render(<NewChatOrTerminalSheet onNewChat={onNewChat} onClose={onClose} />));
  await act(() => byTestId("new-sheet-terminal")?.click());
  const open = container.querySelector<HTMLButtonElement>("[data-button='Open terminal']");
  expect(open?.disabled).toBe(false);
  await act(() => open?.click());
  expect(mocks.create).toHaveBeenCalledWith(expect.objectContaining({ environmentId: "env-1", input: expect.objectContaining({ projectId: "goat2-folder:/" }) }));
  expect(mocks.openTerminalInThread).toHaveBeenCalledWith(expect.anything(), expect.objectContaining({ threadId: "created-thread", cwd: "/", initialInput: "cd ~\r" }));
});

it("shows a creation failure without closing the sheet", async () => {
  mocks.empty = true;
  mocks.create.mockRejectedValueOnce(new Error("creation failed"));
  await act(() => root.render(<NewChatOrTerminalSheet onNewChat={onNewChat} onClose={onClose} />));
  await act(() => byTestId("new-sheet-terminal")?.click());
  const open = container.querySelector<HTMLButtonElement>("[data-button='Open terminal']");
  expect(open?.disabled).toBe(false);
  await act(() => open?.click());
  expect(container.textContent).toContain("creation failed");
  expect(onClose).not.toHaveBeenCalled();
});

it("shows progress and prevents duplicate creation while the request is pending", async () => {
  mocks.empty = true;
  let finish!: (value: unknown) => void;
  mocks.create.mockReturnValueOnce(new Promise((resolve) => { finish = resolve; }));
  await act(() => root.render(<NewChatOrTerminalSheet onNewChat={onNewChat} onClose={onClose} />));
  await act(() => byTestId("new-sheet-terminal")?.click());
  await act(() => container.querySelector<HTMLButtonElement>("[data-button='Open terminal']")?.click());
  expect(container.querySelector<HTMLButtonElement>("[data-button='Opening terminal…']")?.disabled).toBe(true);
  expect(mocks.create).toHaveBeenCalledTimes(1);
  expect(mocks.openTerminalInThread).not.toHaveBeenCalled();
  await act(() => finish({ _tag: "Success", value: { threadId: "created-thread" } }));
  expect(mocks.openTerminalInThread).toHaveBeenCalledTimes(1);
});

afterEach(async () => {
  await act(() => root.unmount());
});

it("offers New chat and New terminal as two named choices, the terminal form folded away", () => {
  expect(byTestId("new-sheet-chat")?.textContent).toContain("New chat");
  expect(byTestId("new-sheet-terminal")?.textContent).toContain("New terminal");
  expect(byTestId("new-sheet-terminal")?.getAttribute("aria-expanded")).toBe("false");
  expect(container.querySelector("[data-button]")).toBeNull();
  expect(byTestId("new-sheet-custom-folder")).toBeNull();
});

it("New chat starts the chat in one tap", async () => {
  await act(() => byTestId("new-sheet-chat")?.click());
  expect(onClose).toHaveBeenCalledTimes(1);
  expect(onNewChat).toHaveBeenCalledTimes(1);
});

it("New terminal shows its machine and folder filled in and opens with one more tap", async () => {
  await act(() => byTestId("new-sheet-terminal")?.click());
  expect(byTestId("new-sheet-terminal")?.getAttribute("aria-expanded")).toBe("true");
  expect(byTestId("new-sheet-machine-env-1")?.getAttribute("aria-selected")).toBe("true");
  const open = container.querySelector<HTMLButtonElement>("[data-button='Open terminal']");
  expect(open?.disabled).toBe(false);
  await act(() => open?.click());
  expect(onNewChat).not.toHaveBeenCalled();
  expect(mocks.openTerminalInThread).toHaveBeenCalledWith(
    expect.anything(),
    expect.objectContaining({ environmentId: "env-1", threadId: "thread-1", cwd: "/work/app" }),
  );
});
