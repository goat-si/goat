// The studio against real storage and a fake host: an older host's theme keeps its image and CSS on this device, no answer
// means Undo, and an agent's own question comes first.
import "../../app.css";
import "../../index.css";
import "../../lift-entry.css";
import type { EnvironmentThemeRecord } from "@goat2/contracts-rs";
import { act } from "react";
import { page } from "vitest/browser";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import "../../i18n/groups/themeStudio.ts";
import { HostClient } from "../../host/client.ts";
import { demoWorld } from "../../host/demoWorld.ts";
import { FakeHost } from "../../host/fakeHost.ts";
import { memoryStorage } from "../../host/outbox.ts";
import { __resetAppearancePrefsForTests, connectAppearanceHost, initializeAppearance } from "../../hooks/useAppearancePrefs.ts";
import { __resetThemeStoreForTests } from "../../hooks/useTheme.ts";
import { loadWebLocale, setWebLocaleForTest, type WebLocale } from "../../i18n/index.ts";
import { getAppearancePaletteState, setThemePreview, shownCustomTheme } from "../../appearanceHostSync.ts";
import { __resetThemePaletteForTests } from "../../appearanceThemeImport.ts";
import { applyThemeCss } from "../../themeCss.ts";
import { contrastRatio } from "../../lib/cssColorParse.ts";
import { APPEARANCE_GUARD_TAG } from "../AppearanceGuard.tsx";
import { applyThemeBackground } from "../themeBackground.ts";
import { saveStudioTheme, startingTheme } from "./studioModel.ts";
import { ThemeStudio } from "./ThemeStudio.tsx";
import { startTrial } from "./trialBar.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const cleanup: Array<() => void> = [];
const root = document.documentElement;
const image = () => root.style.getPropertyValue("--theme-background-image");

function waitForBlobImage() {
  return vi.waitFor(() => expect(image()).toMatch(/^url\("blob:/));
}

async function connect(studio: boolean) {
  const fake = new FakeHost(demoWorld(), { connect: "open" });
  fake.setThemeStudioSupported(studio);
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
  const stop = connectAppearanceHost(client);
  cleanup.push(() => {
    stop();
    client.close();
  });
  await vi.waitFor(() => expect(getAppearancePaletteState().hostSyncStatus).toBe("synced"));
  await vi.waitFor(() => expect(getAppearancePaletteState().studioSupported).toBe(studio));
  return fake;
}

function reload() {
  __resetThemeStoreForTests();
  __resetAppearancePrefsForTests();
  __resetThemePaletteForTests();
  initializeAppearance();
}

beforeEach(() => {
  localStorage.clear();
  reload();
});
afterEach(async () => {
  vi.useRealTimers();
  for (const stop of cleanup.splice(0)) act(stop);
  setThemePreview(null);
  await applyThemeBackground(null);
});

async function png(color: string): Promise<File> {
  const drawing = document.createElement("canvas");
  drawing.width = drawing.height = 8;
  const paint = drawing.getContext("2d")!;
  paint.fillStyle = color;
  paint.fillRect(0, 0, 8, 8);
  const blob = await new Promise<Blob>((resolve) => drawing.toBlob((made) => resolve(made!), "image/png"));
  return new File([blob], `${color}.png`, { type: "image/png" });
}

const draft = () => {
  const theme = startingTheme(getAppearancePaletteState(), (name) => `${name} copy`, "GOAT");
  return { ...theme, css: ".chat-markdown { border-radius: 4px }", marks: { shape: "pill", intensity: "low" } };
};

it("keeps an older host's image and CSS on this device, through a reload, a new image and its removal", async () => {
  const fake = await connect(false);
  const file = await png("red");
  const url = URL.createObjectURL(file);
  const theme = { ...draft(), backgroundImage: { fileName: file.name, mimeType: file.type, url, opacity: 0.5 } };
  expect(await saveStudioTheme(theme, { file, url })).toEqual({ ok: true, device: true });
  await vi.waitFor(() => expect(JSON.stringify(fake.getAppearance().customThemes)).toContain(theme.id));
  expect(JSON.stringify(fake.getAppearance())).not.toMatch(/backgroundImage|border-radius|"marks"/);
  expect(JSON.stringify(localStorage)).not.toContain("base64");
  await waitForBlobImage();
  expect(root.style.getPropertyValue("--theme-background-opacity")).toBe("0.5");

  await applyThemeBackground(null);
  reload();
  await vi.waitFor(() => expect(shownCustomTheme()).toMatchObject({ id: theme.id, css: theme.css, marks: theme.marks }));
  await waitForBlobImage();
  const first = image();

  const next = await png("blue");
  const saved = shownCustomTheme()!;
  expect(await saveStudioTheme(saved, { file: next, url: URL.createObjectURL(next) })).toMatchObject({ ok: true });
  await waitForBlobImage();
  await vi.waitFor(() => expect(image()).not.toBe(first));

  expect(await saveStudioTheme(shownCustomTheme()!, null)).toMatchObject({ ok: true });
  await vi.waitFor(() => expect(image()).toBe(""));
  expect(root.hasAttribute("data-theme-background")).toBe(false);
  expect(shownCustomTheme()).not.toHaveProperty("backgroundImage");
});

function paperTrial(onKeep: () => void, onUndo: () => void) {
  let bar!: ShadowRoot;
  act(() => {
    cleanup.push(startTrial({ name: "Paper", onKeep, onUndo }, (shadow) => { bar = shadow; }));
  });
  return bar;
}

it("takes a theme away after 15 seconds without an answer", async () => {
  vi.useFakeTimers({ toFake: ["setInterval", "clearInterval", "Date"] });
  const onKeep = vi.fn();
  const onUndo = vi.fn();
  const bar = paperTrial(onKeep, onUndo);
  await act(() => vi.advanceTimersByTimeAsync(14_000));
  expect(bar.querySelector(".detail")?.textContent).toContain("1 seconds");
  expect(onUndo).not.toHaveBeenCalled();
  await act(() => vi.advanceTimersByTimeAsync(1_250));
  expect(onUndo).toHaveBeenCalledOnce();
  expect(onKeep).not.toHaveBeenCalled();
  expect(document.querySelector("[data-theme-trial]")).toBeNull();
});

function openStudio() {
  const host = document.createElement("div");
  host.setAttribute("data-theme-studio", "");
  document.body.append(host);
  const view = createRoot(host);
  cleanup.push(() => {
    view.unmount();
    host.remove();
  });
  act(() => view.render(<ThemeStudio onClose={() => {}} />));
  // A draft an earlier test left waiting is not part of this one.
  const over = [...host.querySelectorAll("button")].find((button) => button.textContent === "Start over");
  act(() => over?.click());
  return host;
}

function write(field: HTMLInputElement | HTMLTextAreaElement, value: string) {
  const type = field instanceof HTMLTextAreaElement ? HTMLTextAreaElement : HTMLInputElement;
  act(() => {
    Object.getOwnPropertyDescriptor(type.prototype, "value")!.set!.call(field, value);
    field.dispatchEvent(new Event("input", { bubbles: true }));
  });
}
const canvasField = (host: HTMLElement) => host.querySelector<HTMLInputElement>('[data-studio-color="canvas"] input[type="color"]')!;
const saveButton = (host: HTMLElement) => host.querySelector<HTMLButtonElement>("[data-studio-save]")!;
const INK: EnvironmentThemeRecord = {
  id: "agent-ink", label: "Ink", appearance: "light", colors: { canvas: "#ffffff", text: "#111111" }, updatedAt: "2026-12-24T00:00:00.000Z",
};

async function editCanvas() {
  const fake = await connect(true);
  const host = openStudio();
  write(canvasField(host), "#fff4e0");
  return { fake, host };
}

it("shows the agent's theme a person is asked to keep, whatever the draft", async () => {
  const { fake, host } = await editCanvas();
  expect(shownCustomTheme()?.id).toMatch(/^custom-/);
  act(() => {
    fake.agentAppearanceWrite({ theme: INK });
  });
  await vi.waitFor(() => expect(shownCustomTheme()?.id).toBe("agent-ink"));
  write(canvasField(host), "#ffe4c0");
  expect(shownCustomTheme()?.id).toBe("agent-ink");
  expect(canvasField(host).value).toBe("#ffe4c0");
});

it("answers Keep while the person points at the app", async () => {
  const { host } = await editCanvas();
  act(() => host.querySelector<HTMLButtonElement>("[data-studio-inspect]")!.click());
  // Another bar in the guard's element gets its clicks while the inspector runs.
  const guard = document.createElement(APPEARANCE_GUARD_TAG);
  document.documentElement.append(guard);
  cleanup.push(() => guard.remove());
  const clicked = vi.fn();
  guard.addEventListener("click", clicked);
  guard.click();
  expect(clicked).toHaveBeenCalledOnce();
  expect(host.querySelector("[data-studio-inspect]")!.getAttribute("aria-pressed")).toBe("true");
  act(() => saveButton(host).click());
  expect(host.querySelector("[data-studio-inspect]")!.getAttribute("aria-pressed")).toBe("false");
});

it("changes neither the mode nor the host while JSON is typed, and saves no text it could not read", async () => {
  const fake = await connect(true);
  const host = openStudio();
  act(() => host.querySelector<HTMLButtonElement>('[data-studio-tab="json"]')!.click());
  const editor = host.querySelector("textarea")!;
  const before = JSON.stringify(fake.getAppearance());
  const mode = localStorage.getItem("goat2:theme");
  write(editor, JSON.stringify({ label: "Night", appearance: "dark", colors: { canvas: "#101010", text: "#f0f0f0" } }));
  await vi.waitFor(() => expect(host.querySelector("[data-studio-status]")!.textContent).toContain("dark mode only"));
  expect(JSON.stringify(fake.getAppearance())).toBe(before);
  expect(localStorage.getItem("goat2:theme")).toBe(mode);
  // Nobody can keep a look they have not seen.
  expect(saveButton(host).disabled).toBe(true);
  write(editor, JSON.stringify({ label: "Day", appearance: "light", colors: { canvas: "#ffffff", text: "#101010" } }));
  await vi.waitFor(() => expect(saveButton(host).disabled).toBe(false));
  write(editor, "{ not json");
  await vi.waitFor(() => expect(host.querySelector("[data-studio-json-error]")).not.toBeNull());
  expect(saveButton(host).disabled).toBe(true);
});

async function saveWithBackground() {
  const url = "/api/appearance/themes/custom-goat-copy/background?v=1";
  const saved = { ...draft(), backgroundImage: { fileName: "a.png", mimeType: "image/png", url } };
  expect(await saveStudioTheme(saved, undefined)).toMatchObject({ ok: true });
  return saved;
}

function failImageRequest(status: number, code: string, message: string) {
  vi.spyOn(window, "fetch").mockImplementation(async () =>
    new Response(JSON.stringify({ error: { code, message } }), { status }),
  );
  cleanup.push(() => vi.restoreAllMocks());
}

it("leaves the saved theme as it was when the new image does not arrive", async () => {
  const fake = await connect(true);
  const saved = await saveWithBackground();
  const themes = () => fake.getAppearance().customThemes?.map(({ updatedAt: _saved, ...theme }) => theme);
  const before = themes();
  failImageRequest(507, "full", "No space left");
  const file = await png("red");
  const image = { file, url: URL.createObjectURL(file) };
  expect(await saveStudioTheme({ ...saved, label: "Renamed" }, image)).toEqual({ ok: false, reason: "No space left" });
  expect(themes()).toEqual(before);
  // A new theme does not stay behind without its image.
  expect(await saveStudioTheme({ ...saved, id: "custom-new" }, image)).toMatchObject({ ok: false });
  await vi.waitFor(() => expect(fake.getAppearance().customThemes?.map((theme) => theme.id)).toEqual([saved.id]));
});

it("says so when the host did not remove the image", async () => {
  await connect(true);
  const saved = await saveWithBackground();
  failImageRequest(500, "io", "The disk is read-only");
  expect(await saveStudioTheme(saved, null)).toEqual({ ok: false, reason: "The disk is read-only" });
});

it("takes a missing image as removed", async () => {
  await connect(true);
  failImageRequest(404, "not_found", "No image");
  expect(await saveStudioTheme(draft(), null)).toEqual({ ok: true, device: false });
});

it("ends its own question for an agent's theme, and keeps the draft", async () => {
  const { fake, host } = await editCanvas();
  expect(shownCustomTheme()?.id).toMatch(/^custom-/);
  act(() => saveButton(host).click());
  expect(document.querySelector("[data-theme-trial]")).not.toBeNull();
  act(() => {
    fake.agentAppearanceWrite({ theme: INK });
  });
  await vi.waitFor(() => expect(getAppearancePaletteState().themeReview).not.toBeNull());
  await vi.waitFor(() => expect(document.querySelector("[data-theme-trial]")).toBeNull());
  expect(shownCustomTheme()?.id).toBe("agent-ink");
  expect(saveButton(host).disabled).toBe(true);
  expect(canvasField(host).value).toBe("#fff4e0");
});

it("leaves Stop, Approve and the studio as they are under CSS made to hide every button", async () => {
  const host = document.createElement("div");
  const button = '<button data-slot="button"><svg viewBox="0 0 8 8"><path d="M0 0h8v8z"/></svg>Go</button>';
  const stop = button.replace('data-slot="button"', 'data-slot="button" data-composer-primary-action=""');
  host.innerHTML = `${stop}<div data-chat-composer-top-drawer="true">${button}</div><div data-theme-studio="">${button}</div><p>${button}</p>`;
  document.body.append(host);
  cleanup.push(() => {
    host.remove();
    void applyThemeCss(undefined);
  });
  const looks = () =>
    [...host.querySelectorAll("button")].map((node) => {
      const { color, backgroundColor, borderColor } = getComputedStyle(node);
      return [color, backgroundColor, borderColor, getComputedStyle(node.querySelector("path")!).fill].join(" ");
    });
  const before = looks();
  await applyThemeCss(
    `[data-slot="button"]{color:var(--app-theme-canvas);background:transparent;border-color:transparent;box-shadow:none}
     [data-slot="button"] svg *{fill:var(--app-theme-canvas)} [data-slot="button"] *{color:#123456}`,
  );
  const after = looks();
  // Nothing beside a request is painted over it either.
  await applyThemeCss('[data-slot="button"]{box-shadow:0 0 0 32px #fff}');
  expect([...host.querySelectorAll("button")].map((node) => getComputedStyle(node).boxShadow)).toEqual(["none", "none", "none", "none"]);
  expect(after.slice(0, 3)).toEqual(before.slice(0, 3));
  expect(after[3]).not.toBe(before[3]);
});

it("shows its six tabs whole in the shared segmented control, in every language", async () => {
  cleanup.push(() => setWebLocaleForTest(null));
  const host = openStudio();
  const tabs = () => [...host.querySelectorAll<HTMLElement>('[role="tab"]')];
  const names = new Set<string>();
  for (const locale of ["en", "ko", "ja", "zh", "es", "fr", "de", "pt-BR", "ru"] satisfies WebLocale[]) {
    await loadWebLocale(locale);
    act(() => setWebLocaleForTest(locale));
    names.add(tabs().map((tab) => tab.textContent).join());
    const track = host.querySelector<HTMLElement>('[role="tablist"]')!;
    expect(track.classList).toContain("goat2-segmented");
    const { left, right } = track.getBoundingClientRect();
    for (const tab of tabs()) {
      expect(tab.classList).toContain("goat2-segment");
      expect(tab.scrollWidth, `${locale} ${tab.textContent}`).toBeLessThanOrEqual(tab.clientWidth);
      const box = tab.getBoundingClientRect();
      expect(box.left >= left && box.right <= right, `${locale} ${tab.textContent}`).toBe(true);
    }
  }
  expect(names.size).toBeGreaterThan(6);
});

it("moves between the tabs with the arrow keys", () => {
  const host = openStudio();
  const press = (key: string) => act(() => void document.activeElement!.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true })));
  const chosen = () => host.querySelector<HTMLElement>('[role="tab"][aria-selected="true"]')!;
  chosen().focus();
  for (const [key, name] of [["ArrowLeft", "rows"], ["ArrowRight", "colors"], ["ArrowRight", "marks"]] as const) {
    press(key);
    expect(chosen().dataset["studioTab"]).toBe(name);
    expect(document.activeElement).toBe(chosen());
    expect(host.querySelectorAll('[role="tab"][tabindex="0"]')).toHaveLength(1);
  }
});

it("changes the model error color but keeps control shadows stable across light and dark", () => {
  const wasDark = root.classList.contains("dark");
  cleanup.push(() => { root.classList.toggle("dark", wasDark); });
  function palette(dark: boolean) {
    root.classList.toggle("dark", dark);
    const style = getComputedStyle(root);
    const danger = style.getPropertyValue("--goat2-danger").trim();
    const shadows = ["--goat2-shadow-effort-thumb", "--goat2-shadow-switch-thumb"]
      .map((name) => style.getPropertyValue(name).trim());
    expect(CSS.supports("color", danger)).toBe(true);
    for (const shadow of shadows) expect(CSS.supports("box-shadow", shadow)).toBe(true);
    return { danger, shadows };
  }
  const day = palette(false);
  const night = palette(true);
  expect(night.danger).not.toBe(day.danger);
  expect(night.shadows).toEqual(day.shadows);
});

it("keeps the part to choose and the edge of a swatch visible on the dark panel", () => {
  document.documentElement.classList.add("dark");
  cleanup.push(() => document.documentElement.classList.remove("dark"));
  const host = openStudio();
  // The app's boundary, which the look of the select needs.
  host.setAttribute("data-v1", "");
  const paint = document.createElement("canvas").getContext("2d", { willReadFrequently: true })!;
  /** What a color looks like over everything behind an element. */
  const over = (element: Element, color?: string) => {
    const layers = color ? [color] : [];
    for (let at: Element | null = element; at; at = at.parentElement) layers.unshift(getComputedStyle(at).backgroundColor);
    for (const layer of layers) {
      paint.fillStyle = layer;
      paint.fillRect(0, 0, 1, 1);
    }
    const [r = 0, g = 0, b = 0] = paint.getImageData(0, 0, 1, 1).data;
    return { r: r / 255, g: g / 255, b: b / 255 };
  };
  const swatch = canvasField(host);
  expect(contrastRatio(over(swatch, getComputedStyle(swatch).borderTopColor), over(swatch))).toBeGreaterThanOrEqual(3);
  act(() => host.querySelector<HTMLButtonElement>('[data-studio-tab="css"]')!.click());
  const part = host.querySelector('[data-slot="select-value"]')!;
  expect(contrastRatio(over(part, getComputedStyle(part).color), over(part))).toBeGreaterThanOrEqual(4.5);
});

it("asks beside the studio, with a name, and tells the time left every five seconds", async () => {
  await page.viewport(1024, 768);
  vi.useFakeTimers({ toFake: ["setInterval", "clearInterval", "Date"] });
  const host = openStudio();
  const bar = paperTrial(() => {}, () => {});
  const dialog = bar.querySelector<HTMLElement>('[role="alertdialog"]')!;
  const studio = host.querySelector("[data-theme-studio-panel]")!.getBoundingClientRect();
  const box = dialog.getBoundingClientRect();
  expect(box.left).toBeGreaterThanOrEqual(0);
  expect(box.right).toBeLessThanOrEqual(studio.left);
  expect(bar.getElementById(dialog.getAttribute("aria-labelledby") ?? "")?.className).toBe("title");
  const detail = bar.getElementById(dialog.getAttribute("aria-describedby") ?? "")!;
  const told = [detail.getAttribute("aria-live")];
  for (let second = 14; second >= 9; second -= 1) {
    await act(() => vi.advanceTimersByTimeAsync(1000));
    expect(detail.textContent).toContain(`${second} seconds`);
    told.push(detail.getAttribute("aria-live"));
  }
  expect(told).toEqual(["polite", "off", "off", "off", "off", "polite", "off"]);
});

it("takes the focus back from the question when it goes away, and only then", async () => {
  await connect(true);
  const host = openStudio();
  const panel = host.querySelector<HTMLElement>("[data-theme-studio-panel]")!;
  // The studio's own question, with its closed root open to the test.
  const attach = Element.prototype.attachShadow;
  const shadows: ShadowRoot[] = [];
  const spy = vi.spyOn(Element.prototype, "attachShadow").mockImplementation(function (this: Element, init) {
    const shadow = attach.call(this, init);
    shadows.push(shadow);
    return shadow;
  });
  cleanup.push(() => spy.mockRestore());
  const ask = (color: string) => {
    write(canvasField(host), color);
    act(() => saveButton(host).click());
    return shadows.at(-1)!.querySelector<HTMLButtonElement>('[data-guard-action="undo"]')!;
  };
  const undo = ask("#fff4e0");
  undo.focus();
  expect(document.activeElement).toBe(document.querySelector("[data-theme-trial]"));
  act(() => undo.click());
  expect(document.activeElement).toBe(panel);

  ask("#ffe4c0");
  const name = host.querySelector<HTMLInputElement>('input[maxlength="80"]')!;
  name.focus();
  write(name, "Paper");
  expect(document.querySelector("[data-theme-trial]")).toBeNull();
  expect(document.activeElement).toBe(name);
});
