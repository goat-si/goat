// @vitest-environment jsdom
// The paste question is its own chunk: when that does not load, the paste must end with an answer.
import { classifyTerminalPaste } from "@goat2/client";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { toastManager } from "../components/ui/toast";
import { TerminalPasteConfirm } from "./TerminalPasteConfirm.tsx";
import { useTerminalPasteConfirm } from "./useTerminalPasteConfirm.ts";

const chunk = vi.hoisted(() => ({ loads: 0 }));
vi.mock("./TerminalPasteConfirmModal.tsx", () => ({
  get TerminalPasteConfirmModal() {
    chunk.loads += 1;
    throw new Error("Failed to fetch dynamically imported module");
  },
}));

it("fetches nothing until a question, and cancels the paste when its failed load is dismissed", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const add = vi.spyOn(toastManager, "add");
  let ask!: ReturnType<typeof useTerminalPasteConfirm>["ask"];
  function Terminal() {
    const confirm = useTerminalPasteConfirm();
    ask = confirm.ask;
    return <TerminalPasteConfirm report={confirm.report} onChoice={confirm.answer} />;
  }
  const root = createRoot(document.body.appendChild(document.createElement("div")));
  await act(async () => root.render(<Terminal />));
  expect(chunk.loads).toBe(0);

  for (const question of [1, 2]) {
    let answer!: Promise<string>;
    await act(async () => { answer = ask(classifyTerminalPaste("a\0b", true)); });
    await act(async () => { await vi.waitFor(() => expect(add).toHaveBeenCalledTimes(question)); });
    expect(chunk.loads).toBe(question);
    const toast = add.mock.calls[question - 1]![0] as { onClose: () => void };
    await act(async () => toast.onClose());
    await expect(answer).resolves.toBe("cancel");
  }
  await act(async () => root.unmount());
  vi.unstubAllGlobals();
});
