// @vitest-environment jsdom
// PR-057: Settings > Appearance loads JSZip and the Open VSX search on demand. The theme installer module loads without
// JSZip (it is imported when a package is opened), and the Community themes row loads its search when it opens.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

afterEach(() => {
  vi.doUnmock("jszip");
  vi.doUnmock("./components/settings/ThemeSearchSection");
  vi.resetModules();
  document.body.innerHTML = "";
});

it("loads the Open VSX theme installer without JSZip", async () => {
  vi.resetModules();
  const evaluated = vi.fn();
  vi.doMock("jszip", async (importOriginal) => {
    evaluated();
    return importOriginal();
  });
  const themes = await import("./openVsxThemes.ts");
  expect(typeof themes.importOpenVsxThemeExtension).toBe("function");
  expect(evaluated).not.toHaveBeenCalled();
});

it("loads the Open VSX search only when the Community themes row opens", async () => {
  vi.resetModules();
  const evaluated = vi.fn();
  vi.doMock("./components/settings/ThemeSearchSection", () => {
    evaluated();
    return { ThemeSearchSection: () => createElement("p", { "data-theme-search-stub": "" }, "search") };
  });
  const { ThemeSearchRow } = await import("./ThemeSearchRow.tsx");
  const { V1I18n } = await import("./i18n.tsx");
  const node = document.createElement("div");
  document.body.append(node);
  const root = createRoot(node);
  act(() => root.render(createElement(V1I18n, null, createElement(ThemeSearchRow, { resolvedTheme: "light", setAppearanceMode: () => true, onSaved: () => {} }))));
  expect(evaluated).not.toHaveBeenCalled();
  expect(node.querySelector("[data-theme-search-stub]")).toBeNull();

  await act(async () => {
    node.querySelector<HTMLButtonElement>("[data-theme-search-toggle]")?.click();
    await vi.dynamicImportSettled();
  });
  await act(async () => { for (let i = 0; i < 5; i++) await Promise.resolve(); });
  expect(evaluated).toHaveBeenCalledTimes(1);
  expect(node.querySelector("[data-theme-search-stub]")?.textContent).toBe("search");
  act(() => root.unmount());
});
