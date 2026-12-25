// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { setWebLocaleForTest, type WebLocale } from "../i18n/index.ts";
import { TerminalUrlHoverCard } from "./TerminalUrlHoverCard.tsx";

let root: Root, box: HTMLDivElement;
beforeEach(() => { setWebLocaleForTest("en"); box = document.body.appendChild(document.createElement("div")); root = createRoot(box); });
afterEach(async () => { await act(async () => root.unmount()); document.body.innerHTML = ""; setWebLocaleForTest(null); vi.unstubAllGlobals(); });

const at = { left: 100, top: 200, right: 300, bottom: 216 };
const card = () => document.querySelector<HTMLElement>("[data-terminal-url-card]");

it("shows the host, the whole address and how to open it, and loads nothing", async () => {
  const fetchSpy = vi.fn();
  vi.stubGlobal("fetch", fetchSpy);
  await act(async () => root.render(<TerminalUrlHoverCard text="https://docs.example.com/guide?x=1" at={at} />));
  expect(card()?.textContent).toBe("docs.example.comhttps://docs.example.com/guide?x=1Click to open");
  expect(card()?.querySelectorAll("img, iframe, a, link")).toHaveLength(0);
  expect(card()?.className).toContain("pointer-events-none");
  expect(fetchSpy).not.toHaveBeenCalled();
});

it("has no card for a file path or without a link", async () => {
  await act(async () => root.render(<TerminalUrlHoverCard text="src/app.ts:3" at={at} />));
  expect(card()).toBeNull();
});

it.each<[WebLocale, string]>([["ko", "클릭하면 열려요"], ["ja", "クリックで開く"], ["de", "Zum Öffnen klicken"]])("says how to open it in %s", async (locale, hint) => {
  setWebLocaleForTest(locale);
  await act(async () => root.render(<TerminalUrlHoverCard text="https://a.example/" at={at} />));
  await vi.waitFor(() => expect(card()?.textContent).toContain(hint));
});
