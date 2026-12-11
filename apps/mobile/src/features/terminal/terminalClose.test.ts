import { EnvironmentId, ThreadId } from "@goat2/contracts";
import { expect, it, vi } from "vite-plus/test";

vi.mock("../../components/ui/Dialog", () => ({ confirm: vi.fn(), alert: vi.fn() }));
import * as Dialog from "../../components/ui/Dialog";
import { confirmTerminalClose } from "./terminalClose";

it("closes the chosen terminal only after confirmation and an execution-time grant", async () => {
  const close = vi.fn().mockResolvedValue(true);
  const onClosed = vi.fn();
  let granted = false;
  confirmTerminalClose({
    environmentId: EnvironmentId.make("env"),
    threadId: ThreadId.make("thread"),
    terminals: [{ terminalId: "shell", label: "Shell" }],
    canClose: () => granted,
    close,
    onClosed,
  });
  expect(Dialog.confirm).toHaveBeenLastCalledWith(
    expect.objectContaining({
      title: 'Close terminal "Shell"?',
      message: "This stops the running process and clears its history.",
      destructive: true,
    }),
  );
  expect(close).not.toHaveBeenCalled();
  const confirm = vi.mocked(Dialog.confirm).mock.calls.at(-1)?.[0].onConfirm;
  if (!confirm) throw new Error("Missing confirmation");
  await confirm();
  expect(close).not.toHaveBeenCalled();
  granted = true;
  await confirm();
  expect(close).toHaveBeenCalledWith({
    environmentId: "env",
    input: { threadId: "thread", terminalId: "shell", deleteHistory: true },
  });
  expect(onClosed).toHaveBeenCalledOnce();
});

it("keeps the screen open and reports a failed close", async () => {
  const onClosed = vi.fn();
  confirmTerminalClose({
    environmentId: EnvironmentId.make("env"),
    threadId: ThreadId.make("thread"),
    terminals: [{ terminalId: "shell", label: "Shell" }],
    canClose: () => true,
    close: async () => false,
    onClosed,
  });
  const confirm = vi.mocked(Dialog.confirm).mock.calls.at(-1)?.[0].onConfirm;
  if (!confirm) throw new Error("Missing confirmation");
  await confirm();
  expect(onClosed).not.toHaveBeenCalled();
  expect(Dialog.alert).toHaveBeenCalledWith(
    "Couldn't close terminal",
    "Check the connection and try again.",
  );
});

// GOAT 1 web lib/terminalCloseConfirm.ts: one confirmation names every terminal it closes.
it("asks once for several terminals and closes each of them", async () => {
  const close = vi.fn().mockResolvedValue(true);
  const onClosed = vi.fn();
  confirmTerminalClose({
    environmentId: EnvironmentId.make("env"),
    threadId: ThreadId.make("thread"),
    terminals: [
      { terminalId: "1", label: "Terminal 1" },
      { terminalId: "2", label: "Terminal 2" },
    ],
    canClose: () => true,
    close,
    onClosed,
  });
  expect(Dialog.confirm).toHaveBeenLastCalledWith(
    expect.objectContaining({
      title: "Close 2 terminals?",
      message:
        'This stops their running processes and clears their histories: "Terminal 1", "Terminal 2".',
      destructive: true,
    }),
  );
  const confirm = vi.mocked(Dialog.confirm).mock.calls.at(-1)?.[0].onConfirm;
  if (!confirm) throw new Error("Missing confirmation");
  await confirm();
  expect(close.mock.calls.map(([request]) => request.input.terminalId)).toEqual(["1", "2"]);
  expect(onClosed).toHaveBeenCalledOnce();
});
