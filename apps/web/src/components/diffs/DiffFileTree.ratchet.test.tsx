// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { DiffFileTree } from "./DiffFileTree";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const { model, item, directory } = vi.hoisted(() => {
  const item = { isDirectory: () => false, select: vi.fn() };
  const directory = { expand: vi.fn(), isExpanded: () => true };
  const model = { setIcons: vi.fn(), resetPaths: vi.fn(), setGitStatus: vi.fn(), getItem: vi.fn((path: string) => path.endsWith("/") ? directory : item), getSelectedPaths: () => [], scrollToPath: vi.fn(), subscribe: () => () => {} };
  return { model, item, directory };
});
vi.mock("@pierre/trees/react", () => ({ FileTree: () => null, useFileTree: () => ({ model }) }));
vi.mock("~/hooks/useTheme", () => ({ useTheme: () => ({ resolvedTheme: "light" }) }));
vi.mock("../files/fileTreeExpansion", () => ({ areAllDirectoriesExpanded: () => true, setAllDirectoriesExpanded: () => {}, subscribeOncePerTask: () => () => {} }));

it("reveals every ancestor of a selected file", async () => {
  const element = document.createElement("div");
  const root = createRoot(element);
  await act(async () => root.render(<DiffFileTree entries={[{ path: "a/😀/file" }]} selectedPath="a/😀/file" onSelectFile={() => {}} ariaLabel="Files" />));
  expect(model.getItem).toHaveBeenCalledWith("a/");
  expect(model.getItem).toHaveBeenCalledWith("a/😀/");
  expect(directory.expand).toHaveBeenCalledTimes(2);
  expect(item.select).toHaveBeenCalled();
  await act(async () => root.unmount());
});
