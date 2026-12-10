// Every way into a thread's terminal (the + sheet, the Threads tab's Terminals view) opens the terminal on its own
// screen; the chat screen never hosts one.
import { describe, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({ stage: vi.fn() }));
vi.mock("../../lib/uuid", () => ({ uuidv4: () => "uuid" }));
vi.mock("./terminalLaunchContext", () => ({ stagePendingTerminalLaunch: mocks.stage }));

import { openTerminalInThread } from "./openThreadTerminal";

describe("openTerminalInThread", () => {
  it("opens an existing terminal on the terminal screen", () => {
    const navigate = vi.fn();
    openTerminalInThread({ navigate } as never, {
      environmentId: "env-1" as never,
      threadId: "thread-1" as never,
      terminalId: "term-2",
      listedTerminalIds: ["term-1", "term-2"],
    });
    expect(navigate).toHaveBeenCalledWith("ThreadTerminal", { environmentId: "env-1", threadId: "thread-1", terminalId: "term-2" });
    expect(mocks.stage).not.toHaveBeenCalled();
  });

  it("stages a new terminal's folder and opens it on the terminal screen", () => {
    const navigate = vi.fn();
    openTerminalInThread({ navigate } as never, {
      environmentId: "env-1" as never,
      threadId: "thread-1" as never,
      cwd: "/work/app",
      initialInput: "cd ~/code\r",
      listedTerminalIds: [],
    });
    const [route, params] = navigate.mock.calls[0] as [string, { terminalId: string }];
    expect(route).toBe("ThreadTerminal");
    expect(mocks.stage).toHaveBeenCalledWith({
      target: { environmentId: "env-1", threadId: "thread-1", terminalId: params.terminalId },
      launch: { cwd: "/work/app", worktreePath: null, initialInput: "cd ~/code\r" },
    });
  });
});
