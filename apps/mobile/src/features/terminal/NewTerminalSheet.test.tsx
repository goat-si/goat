// @vitest-environment jsdom
// The terminal launcher for people with many machines: machines first (search, recent pins, online state), then the
// folder, then one Open terminal tap. It also renders on Hermes, which has no Array.prototype.toSorted: TestFlight
// 1.0.0 (29948849) showed "This screen couldn't be displayed — TypeError: undefined is not a function" there.
import { act } from "react";
import { createRoot } from "react-dom/client";
import type { ReactNode } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({
  openTerminalInThread: vi.fn(),
  create: vi.fn(),
  setting: "last",
  last: null as string | null,
  known: true,
  hub: null as string | null,
  fleet: [] as Array<{ environmentId: string; label: string; status: string }>,
  shells: [] as Array<Record<string, unknown>>,
  noTerminalScope: new Set<string>(),
}));

vi.mock("../../state/lastExecutionMachine", () => ({
  rememberExecutionMachine: (_: string, id: string) => {
    mocks.last = id;
  },
}));
vi.mock("../../state/execution-machine/useExecutionMachine", async () => {
  const { resolveMobileMachine } = await import("../../state/execution-machine/mobileExecutionMachine");
  const { EnvironmentId } = await import("@goat2/contracts");
  const { parseRemoteMachineKey } = await import("../../lib/fleetMachineKey");
  return {
    useExecutionMachine: () => {
      const primary = EnvironmentId.make("env-1");
      const machines = mocks.fleet.map((m) => {
        const environmentId = EnvironmentId.make(m.environmentId);
        return {
          environmentId,
          nodeId: parseRemoteMachineKey(environmentId)?.nodeId ?? environmentId,
          name: m.label,
          available: m.status === "online",
        };
      });
      const catalog = {
        primary,
        localName: "Studio",
        localNodeId: primary,
        hubNodeId: mocks.hub,
        fleetKnown: true,
        machines,
      };
      return {
        ...catalog,
        ...resolveMobileMachine(catalog, mocks.setting, mocks.known, mocks.last),
      };
    },
  };
});
vi.mock("react-native", async () => {
  const doubles = await import("./rnDomTestDoubles.test-support");
  return {
    View: doubles.View,
    ScrollView: doubles.ScrollView,
    Pressable: doubles.Pressable,
    TextInput: (props: { testID?: string; value?: string; onChangeText?: (text: string) => void }) => (
      <input data-testid={props.testID} value={props.value} onChange={(event) => props.onChangeText?.(event.target.value)} />
    ),
  };
});
vi.mock("react-native-safe-area-context", () => ({ useSafeAreaInsets: () => ({ top: 0, bottom: 0, left: 0, right: 0 }) }));
vi.mock("../../components/ui/AppText", async () => ({ AppText: (await import("./rnDomTestDoubles.test-support")).Text }));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: (props: { name: unknown }) => <i data-icon={String(props.name)} /> }));
vi.mock("../../components/ui/Button", () => ({
  Button: (props: { label: string; disabled?: boolean; onPress: () => void }) => (
    <button type="button" data-button={props.label} disabled={props.disabled} onClick={props.onPress}>
      {props.label}
    </button>
  ),
}));
vi.mock("../../components/ui/ModalSheet", () => ({
  ModalSheet: (props: { title: string; children?: ReactNode }) => <section aria-label={props.title}>{props.children}</section>,
}));
vi.mock("../../i18n/safeGT", async () => {
  const { gtStub } = await import("./rnDomTestDoubles.test-support");
  return { useSafeGT: () => gtStub };
});
vi.mock("@react-navigation/native", () => ({ useNavigation: () => ({ navigate: vi.fn() }) }));
vi.mock("../../state/session", () => ({ readEnvironmentScope: (id: string) => !mocks.noTerminalScope.has(id) }));
vi.mock("../fleet/useFleetMachines", () => ({ useFleetMachines: () => mocks.fleet }));
vi.mock("../../state/entities", () => ({
  useEnvironmentServerConfig: () => null,
  useThreadShells: () => mocks.shells,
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
vi.mock("./openThreadTerminal", () => ({ openTerminalInThread: mocks.openTerminalInThread }));
vi.mock("./useTerminalSummariesAcross", () => ({ useTerminalSummariesAcross: () => [] }));

import { NewTerminalSheet } from "./NewTerminalSheet";
import { resetTerminalLauncherMemoryForTests } from "./terminalLauncherMemory";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const onClose = vi.fn();
let container: HTMLDivElement;
let root: ReturnType<typeof createRoot>;
const byTestId = <T extends HTMLElement = HTMLButtonElement>(id: string) => container.querySelector<T>('[data-testid="' + id + '"]');
const openButton = () => container.querySelector<HTMLButtonElement>("[data-button='Open terminal']");
const render = () => act(() => root.render(<NewTerminalSheet onClose={onClose} />));
const type = async (id: string, text: string) => {
  const input = byTestId<HTMLInputElement>(id)!;
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
  await act(() => {
    setter.call(input, text);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
};
const machineRows = () =>
  [...container.querySelectorAll<HTMLButtonElement>('[data-testid^="terminal-launcher-machine-"]')].map((row) =>
    row.getAttribute("data-testid")!.replace("terminal-launcher-machine-", ""),
  );

const studio = { environmentId: "env-1", label: "Studio", status: "online" };
const studioChat = { environmentId: "env-1", id: "thread-1", projectId: "p1", worktreePath: null, updatedAt: "2026-12-10T10:00:00Z", source: {} };

beforeEach(async () => {
  resetTerminalLauncherMemoryForTests();
  mocks.setting = "last";
  mocks.last = null;
  mocks.known = true;
  mocks.hub = null;
  mocks.fleet = [studio];
  mocks.shells = [studioChat];
  mocks.noTerminalScope.clear();
  onClose.mockClear();
  mocks.openTerminalInThread.mockClear();
  mocks.create.mockReset().mockResolvedValue({ _tag: "Success", value: { threadId: "created-thread" } });
  container = document.createElement("div");
  root = createRoot(container);
  await render();
});

afterEach(async () => {
  await act(() => root.unmount());
});

it("renders and opens a terminal on Hermes, which has no Array.prototype.toSorted", async () => {
  const arrayPrototype = Array.prototype as unknown as Record<string, unknown>;
  const saved = arrayPrototype.toSorted;
  delete arrayPrototype.toSorted;
  try {
    mocks.shells = [studioChat, { ...studioChat, id: "thread-2", updatedAt: "2026-12-10T11:00:00Z", worktreePath: "/work/newer" }];
    await render();
    expect(byTestId("terminal-launcher-machine-env-1")?.getAttribute("aria-selected")).toBe("true");
    await act(() => openButton()?.click());
    expect(mocks.openTerminalInThread).toHaveBeenCalledWith(
      expect.anything(),
      expect.objectContaining({ environmentId: "env-1", threadId: "thread-2", cwd: "/work/newer" }),
    );
  } finally {
    arrayPrototype.toSorted = saved;
  }
});

it("starts on the only machine and its recent folder, so Open terminal is the one tap left", async () => {
  expect(byTestId("terminal-launcher-search")).toBeNull();
  expect(container.textContent).toContain("Folder on Studio");
  expect(container.textContent).toContain("Studio · /work/app");
  await act(() => openButton()?.click());
  expect(onClose).toHaveBeenCalledTimes(1);
  expect(mocks.openTerminalInThread).toHaveBeenCalledWith(
    expect.anything(),
    expect.objectContaining({ environmentId: "env-1", threadId: "thread-1", cwd: "/work/app" }),
  );
});

it("lists a dozen machines with search, recent ones first and offline ones disabled", async () => {
  mocks.last = "env-7";
  mocks.fleet = [
    studio,
    ...Array.from({ length: 11 }, (_, index) => ({
      environmentId: "env-" + String(index + 2),
      label: "box-" + String(index + 2).padStart(2, "0"),
      status: index % 4 === 0 ? "offline" : "online",
    })),
  ];
  mocks.shells = [studioChat, { ...studioChat, id: "t-7", environmentId: "env-7", updatedAt: "2026-12-10T12:00:00Z", worktreePath: "/srv/seven" }];
  await render();
  expect(byTestId("terminal-launcher-search")).not.toBeNull();
  expect(container.textContent).toContain("Recent");
  expect(machineRows().slice(0, 2)).toEqual(["env-7", "env-1"]);
  expect(machineRows()).toHaveLength(12);
  const offline = byTestId("terminal-launcher-machine-env-2")!;
  expect(offline.disabled).toBe(true);
  expect(offline.getAttribute("aria-label")).toBe("box-02, Offline");
  expect(byTestId("terminal-launcher-machine-env-7")?.getAttribute("aria-selected")).toBe("true");

  await type("terminal-launcher-search", "BOX-1");
  // box-10 is offline, so it follows the online matches.
  expect(machineRows()).toEqual(["env-11", "env-12", "env-10"]);
  expect(container.textContent).not.toContain("Recent");
  await type("terminal-launcher-search", "zzz");
  expect(byTestId("terminal-launcher-no-match")?.textContent).toContain("zzz");
});

it("picking a machine moves the folder choice to that machine's folders", async () => {
  mocks.fleet = [studio, { environmentId: "env-2", label: "Lab", status: "online" }];
  mocks.shells = [studioChat, { ...studioChat, id: "lab-chat", environmentId: "env-2", worktreePath: "/lab/repo", updatedAt: "2026-12-09T10:00:00Z" }];
  await render();
  await act(() => byTestId("terminal-launcher-machine-env-2")?.click());
  expect(container.textContent).toContain("Folder on Lab");
  expect(byTestId("terminal-launcher-folder-repo")?.getAttribute("aria-selected")).toBe("true");
  expect(byTestId("terminal-launcher-folder-app")).toBeNull();
  await act(() => openButton()?.click());
  expect(mocks.openTerminalInThread).toHaveBeenCalledWith(
    expect.anything(),
    expect.objectContaining({ environmentId: "env-2", threadId: "lab-chat", cwd: "/lab/repo" }),
  );
});

it("remembers the last machine and folder for the next launch", async () => {
  mocks.fleet = [studio, { environmentId: "env-2", label: "Lab", status: "online" }];
  mocks.shells = [studioChat, { ...studioChat, id: "lab-chat", environmentId: "env-2", worktreePath: "/lab/repo", updatedAt: "2026-12-09T10:00:00Z" }];
  await render();
  await act(() => byTestId("terminal-launcher-machine-env-2")?.click());
  await act(() => openButton()?.click());
  mocks.openTerminalInThread.mock.calls[0]?.[1].onOpened();
  await act(() => root.unmount());
  root = createRoot(container);
  await render();
  expect(byTestId("terminal-launcher-machine-env-2")?.getAttribute("aria-selected")).toBe("true");
  expect(container.textContent).toContain("Lab · /lab/repo");
});

it("a typed home path keeps spaces and runs one quoted cd", async () => {
  await type("terminal-launcher-custom-folder", "~/my code/app");
  await act(() => openButton()?.click());
  expect(mocks.openTerminalInThread).toHaveBeenCalledWith(
    expect.anything(),
    expect.objectContaining({ threadId: "thread-1", cwd: "/work/app", initialInput: "cd ~/'my code/app'\r" }),
  );
});

it("home opens in the newest chat that has a real folder, never in one whose folder is ~ (a GOAT Bot chat)", async () => {
  mocks.shells = [studioChat, { ...studioChat, id: "bot-chat", worktreePath: "~", projectId: "bot", updatedAt: "2026-12-10T12:00:00Z" }];
  await render();
  expect(byTestId("terminal-launcher-folder-~")).not.toBeNull();
  expect(container.querySelectorAll('[data-testid="terminal-launcher-folder-~"]')).toHaveLength(1);
  await act(() => byTestId("terminal-launcher-folder-~")?.click());
  await act(() => openButton()?.click());
  expect(mocks.openTerminalInThread).toHaveBeenCalledWith(
    expect.anything(),
    expect.objectContaining({ threadId: "thread-1", cwd: "/work/app", initialInput: "cd ~\r" }),
  );
});

it("a relative path is refused with a reason, never opened", async () => {
  await type("terminal-launcher-custom-folder", "code/app");
  expect(openButton()?.disabled).toBe(true);
  expect(byTestId("terminal-launcher-message")?.textContent).toContain("Type a full folder path");
});

it("creates a backing chat on a paired machine with none, then opens the terminal", async () => {
  mocks.shells = [];
  await render();
  await act(() => openButton()?.click());
  expect(mocks.create).toHaveBeenCalledWith(expect.objectContaining({ environmentId: "env-1", input: expect.objectContaining({ projectId: "goat2-folder:/" }) }));
  expect(mocks.openTerminalInThread).toHaveBeenCalledWith(expect.anything(), expect.objectContaining({ threadId: "created-thread", cwd: "/", initialInput: "cd ~\r" }));
});

it("shows a creation failure and keeps the launcher open for a retry", async () => {
  mocks.shells = [];
  mocks.create.mockRejectedValueOnce(new Error("creation failed"));
  await render();
  await act(() => openButton()?.click());
  expect(byTestId("terminal-launcher-message")?.textContent).toContain("creation failed");
  expect(onClose).not.toHaveBeenCalled();
  await act(() => openButton()?.click());
  expect(mocks.openTerminalInThread).toHaveBeenCalledTimes(1);
});

it("shows progress and sends one creation while it is pending", async () => {
  mocks.shells = [];
  let finish!: (value: unknown) => void;
  mocks.create.mockReturnValueOnce(new Promise((resolve) => { finish = resolve; }));
  await render();
  await act(() => openButton()?.click());
  expect(container.querySelector<HTMLButtonElement>("[data-button='Opening terminal…']")?.disabled).toBe(true);
  expect(mocks.create).toHaveBeenCalledTimes(1);
  await act(() => finish({ _tag: "Success", value: { threadId: "created-thread" } }));
  expect(mocks.openTerminalInThread).toHaveBeenCalledTimes(1);
});

it("closing the launcher while its chat is being created opens no terminal afterwards", async () => {
  mocks.shells = [];
  let finish!: (value: unknown) => void;
  mocks.create.mockReturnValueOnce(new Promise((resolve) => { finish = resolve; }));
  await render();
  await act(() => openButton()?.click());
  await act(() => root.unmount());
  root = createRoot(container);
  await act(() => finish({ _tag: "Success", value: { threadId: "created-thread" } }));
  expect(mocks.openTerminalInThread).not.toHaveBeenCalled();
  expect(onClose).not.toHaveBeenCalled();
});

it.each(["offline", "removed", "denied"])("blocks Open when the explicit machine is %s until another pick", async (reason) => {
  const lab = { environmentId: "env-2", label: "Lab", status: "online" };
  mocks.fleet = [studio, lab];
  mocks.shells = [studioChat, { ...studioChat, id: "lab-chat", environmentId: "env-2", worktreePath: "/lab/repo", updatedAt: "2026-12-09T10:00:00Z" }];
  await render();
  await act(() => byTestId("terminal-launcher-machine-env-2")?.click());
  await type("terminal-launcher-custom-folder", "/lab/other");
  expect(container.textContent).toContain("Lab · /lab/other");
  if (reason === "removed") mocks.fleet = [studio];
  if (reason === "offline") mocks.fleet = [studio, { ...lab, status: "offline" }];
  if (reason === "denied") mocks.noTerminalScope.add("env-2");
  await render();
  expect(openButton()?.disabled).toBe(true);
  expect(byTestId("terminal-launcher-machine-env-1")?.getAttribute("aria-selected")).toBe("false");
  if (reason === "removed") {
    expect(container.textContent).toContain("Lab is no longer in your fleet.");
  } else {
    expect(byTestId("terminal-launcher-machine-env-2")?.getAttribute("aria-selected")).toBe("true");
  }
  await act(() => openButton()?.click());
  expect(mocks.openTerminalInThread).not.toHaveBeenCalled();
  await act(() => byTestId("terminal-launcher-machine-env-1")?.click());
  expect(openButton()?.disabled).toBe(false);
  expect(byTestId("terminal-launcher-machine-env-1")?.getAttribute("aria-selected")).toBe("true");
  expect(byTestId<HTMLInputElement>("terminal-launcher-custom-folder")?.value).toBe("");
  expect(container.textContent).toContain("Studio · /work/app");
});

it("a linked machine without a chat, or without terminal access, says why and cannot be picked", async () => {
  mocks.fleet = [
    studio,
    { environmentId: "goat2-fleet-remote:env-1:node-a", label: "cc-05", status: "online" },
    { environmentId: "env-3", label: "Locked", status: "online" },
  ];
  mocks.noTerminalScope.add("env-3");
  await render();
  const remote = byTestId("terminal-launcher-machine-goat2-fleet-remote:env-1:node-a")!;
  expect(remote.disabled).toBe(true);
  expect(remote.getAttribute("aria-label")).toBe("cc-05, Start a chat on this machine first");
  expect(byTestId("terminal-launcher-machine-env-3")?.getAttribute("aria-label")).toBe("Locked, No terminal access");
});

it("opens a linked machine's terminal through its existing chat", async () => {
  mocks.setting = "node-a";
  mocks.fleet = [
    { environmentId: "goat2-fleet-remote:env-1:node-a", label: "cc-05", status: "online" },
  ];
  mocks.shells = [
    { ...studioChat, id: "goat2-remote:node-a:t9", worktreePath: "/home/cc/repo", source: { remoteMachine: { nodeId: "node-a", name: "cc-05" } } },
  ];
  await render();
  await act(() => openButton()?.click());
  expect(mocks.openTerminalInThread).toHaveBeenCalledWith(
    expect.anything(),
    expect.objectContaining({ environmentId: "env-1", threadId: "goat2-remote:node-a:t9", cwd: "/home/cc/repo" }),
  );
});

it("with no machine paired, Open terminal is off and says to pair one", async () => {
  mocks.fleet = [];
  mocks.shells = [];
  await render();
  expect(openButton()?.disabled).toBe(true);
  expect(byTestId("terminal-launcher-message")?.textContent).toContain("Pair a machine");
});

it("waits for the terminal to become live before remembering the machine", async () => {
  await act(() => openButton()?.click());
  expect(mocks.openTerminalInThread.mock.calls[0]?.[1].onOpened).toBeTypeOf("function");
});

it("blocks an offline Hub or pending default even with an online chat, until an explicit pick", async () => {
  mocks.fleet = [studio, { environmentId: "lab", label: "Lab", status: "offline" }];
  mocks.setting = "hub";
  mocks.hub = "lab";
  mocks.known = false;
  await render();
  expect(openButton()?.disabled).toBe(true);
  mocks.known = true;
  await render();
  expect(container.textContent).toContain("Lab is offline.");
  expect(openButton()?.disabled).toBe(true);
  await act(() => byTestId("terminal-launcher-machine-env-1")?.click());
  expect(openButton()?.disabled).toBe(false);
});

it("never substitutes a different chat for a default without a folder or terminal access", async () => {
  mocks.setting = "cloud";
  mocks.fleet = [
    studio,
    { environmentId: "goat2-fleet-remote:env-1:cloud", label: "Cloud", status: "online" },
  ];
  await render();
  expect(container.textContent).toContain("New thread on Cloud");
  expect(openButton()?.disabled).toBe(true);
  mocks.noTerminalScope.add("env-1");
  await render();
  expect(byTestId("terminal-launcher-message")?.textContent).toBe("No terminal access");
  expect(openButton()?.disabled).toBe(true);
});
