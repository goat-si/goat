// The studio against real storage and a fake host: an older host's theme keeps its image and CSS on this device, no answer
// means Undo, and an agent's own question comes first.
import "../../app.css";
import "../../index.css";
import type { EnvironmentThemeRecord } from "@goat2/contracts-rs";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import "../../i18n/groups/themeStudio.ts";
import { HostClient } from "../../host/client.ts";
import { demoWorld } from "../../host/demoWorld.ts";
import { FakeHost } from "../../host/fakeHost.ts";
import { memoryStorage } from "../../host/outbox.ts";
import { __resetAppearancePrefsForTests, connectAppearanceHost, initializeAppearance } from "../../hooks/useAppearancePrefs.ts";
import { __resetThemeStoreForTests } from "../../hooks/useTheme.ts";
import { getAppearancePaletteState, setThemePreview, shownCustomTheme } from "../../appearanceHostSync.ts";
import { __resetThemePaletteForTests } from "../../appearanceThemeImport.ts";
import { applyThemeBackground } from "../themeBackground.ts";
import { saveStudioTheme, startingTheme } from "./studioModel.ts";
import { ThemeStudio } from "./ThemeStudio.tsx";
import { startTrial } from "./trialBar.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const cleanup: Array<() => void> = [];
const root = document.documentElement;
const image = () => root.style.getPropertyValue("--theme-background-image");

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
  await vi.waitFor(() => expect(image()).toMatch(/^url\("blob:/));
  expect(root.style.getPropertyValue("--theme-background-opacity")).toBe("0.5");

  await applyThemeBackground(null);
  reload();
  await vi.waitFor(() => expect(shownCustomTheme()).toMatchObject({ id: theme.id, css: theme.css, marks: theme.marks }));
  await vi.waitFor(() => expect(image()).toMatch(/^url\("blob:/));
  const first = image();

  const next = await png("blue");
  const saved = shownCustomTheme()!;
  expect(await saveStudioTheme(saved, { file: next, url: URL.createObjectURL(next) })).toMatchObject({ ok: true });
  await vi.waitFor(() => expect(image()).toMatch(/^url\("blob:/));
  await vi.waitFor(() => expect(image()).not.toBe(first));

  expect(await saveStudioTheme(shownCustomTheme()!, null)).toMatchObject({ ok: true });
  await vi.waitFor(() => expect(image()).toBe(""));
  expect(root.hasAttribute("data-theme-background")).toBe(false);
  expect(shownCustomTheme()).not.toHaveProperty("backgroundImage");
});

it("takes a theme away after 15 seconds without an answer", async () => {
  vi.useFakeTimers({ toFake: ["setInterval", "clearInterval", "Date"] });
  const onKeep = vi.fn();
  const onUndo = vi.fn();
  let bar!: ShadowRoot;
  act(() => {
    cleanup.push(startTrial({ name: "Paper", onKeep, onUndo }, (shadow) => { bar = shadow; }));
  });
  await act(() => vi.advanceTimersByTimeAsync(14_000));
  expect(bar.querySelector(".detail")?.textContent).toContain("1 seconds");
  expect(onUndo).not.toHaveBeenCalled();
  await act(() => vi.advanceTimersByTimeAsync(1_250));
  expect(onUndo).toHaveBeenCalledOnce();
  expect(onKeep).not.toHaveBeenCalled();
  expect(document.querySelector("[data-theme-trial]")).toBeNull();
});

it("gives way to an agent's theme, and keeps the draft", async () => {
  const fake = await connect(true);
  const host = document.createElement("div");
  document.body.append(host);
  const view = createRoot(host);
  cleanup.push(() => {
    view.unmount();
    host.remove();
  });
  act(() => view.render(<ThemeStudio onClose={() => {}} />));
  const field = host.querySelector<HTMLInputElement>('[data-studio-color="canvas"] input[type="color"]')!;
  const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
  act(() => {
    set.call(field, "#fff4e0");
    field.dispatchEvent(new Event("input", { bubbles: true }));
  });
  expect(shownCustomTheme()?.id).toMatch(/^custom-/);
  act(() => host.querySelector<HTMLButtonElement>("[data-studio-save]")!.click());
  expect(document.querySelector("[data-theme-trial]")).not.toBeNull();
  const agent: EnvironmentThemeRecord = {
    id: "agent-ink", label: "Ink", appearance: "light", colors: { canvas: "#ffffff", text: "#111111" }, updatedAt: "2026-12-24T00:00:00.000Z",
  };
  act(() => {
    fake.agentAppearanceWrite({ theme: agent });
  });
  await vi.waitFor(() => expect(getAppearancePaletteState().themeReview).not.toBeNull());
  await vi.waitFor(() => expect(document.querySelector("[data-theme-trial]")).toBeNull());
  expect(shownCustomTheme()?.id).toBe("agent-ink");
  expect(host.querySelector<HTMLButtonElement>("[data-studio-save]")!.disabled).toBe(true);
  expect(host.querySelector<HTMLInputElement>('[data-studio-color="canvas"] input[type="color"]')!.value).toBe("#fff4e0");
});
