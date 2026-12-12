// @vitest-environment jsdom
// P14-4a deferredDialog: a dialog every screen mounts closed is its own chunk. Closed and not yet loaded it draws and
// fetches nothing; once its chunk is there every instance mounts closed, as before the split, so opening plays the enter
// animation; opening it after a failed load fetches the chunk again instead of showing the old failure.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { deferredDialog } from "./deferredDialog.ts";
import { toastManager } from "./components/ui/toast";

interface DialogProps { readonly open: boolean; readonly onClose: () => void }
const Dialog = ({ open }: DialogProps) => <div data-dialog={open ? "open" : "closed"} />;
const chunkError = () => new Error("Failed to fetch dynamically imported module: /assets/HelpDocsDialog-x.js");
const flush = () => act(async () => { for (let i = 0; i < 5; i++) await Promise.resolve(); });

let node: HTMLDivElement;
beforeEach(() => {
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
  node = document.createElement("div");
  document.body.append(node);
  vi.spyOn(console, "error").mockImplementation(() => {});
});
afterEach(() => { vi.restoreAllMocks(); document.body.innerHTML = ""; });

it("a closed dialog draws and fetches nothing until its chunk loads, then mounts closed and opens in place", async () => {
  const load = vi.fn(() => Promise.resolve(Dialog));
  const Deferred = deferredDialog(load, (props: DialogProps) => props.open, (props) => props.onClose());
  const root = createRoot(node);
  act(() => root.render(<Deferred open={false} onClose={() => {}} />));
  await flush();
  expect(load).not.toHaveBeenCalled();
  expect(node.innerHTML).toBe("");

  await act(() => Deferred.preload());
  await flush();
  expect(node.querySelector("[data-dialog]")?.getAttribute("data-dialog")).toBe("closed");

  const mounted = node.querySelector("[data-dialog]");
  act(() => root.render(<Deferred open onClose={() => {}} />));
  expect(node.querySelector("[data-dialog]")).toBe(mounted);
  expect(mounted?.getAttribute("data-dialog")).toBe("open");
  expect(load).toHaveBeenCalledTimes(1);
  act(() => root.unmount());
});

it("a failed load raises the toast while open, dismissing it closes the owner, and the next open fetches again", async () => {
  const load = vi.fn<() => Promise<typeof Dialog>>().mockRejectedValueOnce(chunkError()).mockResolvedValueOnce(Dialog);
  const onClose = vi.fn();
  const add = vi.spyOn(toastManager, "add");
  const Deferred = deferredDialog(load, (props: DialogProps) => props.open, (props) => props.onClose());
  const root = createRoot(node);
  act(() => root.render(<Deferred open onClose={onClose} />));
  await flush();
  expect(load).toHaveBeenCalledTimes(1);
  expect(add).toHaveBeenCalledTimes(1);

  act(() => add.mock.calls[0]?.[0].onClose?.());
  expect(onClose).toHaveBeenCalledTimes(1);
  act(() => root.render(<Deferred open={false} onClose={onClose} />));
  await flush();
  expect(load).toHaveBeenCalledTimes(1);

  act(() => root.render(<Deferred open onClose={onClose} />));
  await flush();
  expect(load).toHaveBeenCalledTimes(2);
  expect(node.querySelector("[data-dialog]")?.getAttribute("data-dialog")).toBe("open");
  act(() => root.unmount());
});

