// @vitest-environment jsdom
// Theme parts newer than a host: what a studio theme becomes on a host that keeps them, and on one that does not.
import type { EnvironmentThemeRecord } from "@goat2/contracts-rs";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { memoryStorage } from "../host/outbox.ts";
import {
  __resetAppearanceHostSyncForTests,
  addImportedCustomTheme,
  addImportedCustomThemeThroughHost,
  connectAppearanceHost,
  getAppearancePaletteState,
  savePersonLayout,
  setThemePreview,
  shownCustomTheme,
} from "../appearanceHostSync.ts";
import { CUSTOM_THEMES_STORAGE_KEY, type ImportedThemePalette } from "../appearanceThemeImport.ts";
import { setDeviceThemeExtras } from "./themeDeviceExtras.ts";

const NEW_CSS = ".chat-markdown { border-radius: 4px }";
const STUDIO: ImportedThemePalette = {
  id: "custom-paper",
  label: "Paper",
  appearance: "light",
  colors: { canvas: "#ffffff", text: "#111111" },
  variants: { dark: { canvas: "#101010", text: "#f5f5f5" } },
  css: NEW_CSS,
  marks: { shape: "plate", intensity: "high" },
  variantMarks: { dark: { intensity: "low" } },
  backgroundImage: { fileName: "a.png", mimeType: "image/png", url: "goat2-device:custom-paper", opacity: 0.4 },
  source: "native-json",
};
const PLAIN: ImportedThemePalette = { ...STUDIO, id: "custom-plain", label: "Plain" };
delete (PLAIN as { css?: string }).css;

const open: Array<() => void> = [];
async function connect(studio: boolean, fake = new FakeHost(demoWorld(), { connect: "open" })) {
  fake.setThemeStudioSupported(studio);
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
  const stop = connectAppearanceHost(client);
  open.push(() => {
    stop();
    client.close();
  });
  await vi.waitFor(() => expect(getAppearancePaletteState().hostSyncStatus).toBe("synced"));
  await vi.waitFor(() => expect(getAppearancePaletteState().studioSupported).toBe(studio));
  return fake;
}
const stored = (fake: FakeHost) => fake.getAppearance().customThemes as ReadonlyArray<EnvironmentThemeRecord & Record<string, unknown>>;

beforeEach(() => {
  localStorage.clear();
  __resetAppearanceHostSyncForTests();
});
afterEach(() => {
  for (const close of open.splice(0)) close();
  __resetAppearanceHostSyncForTests();
  vi.restoreAllMocks();
});

const HOSTED_IMAGE = { ...STUDIO.backgroundImage, url: "/api/appearance/themes/custom-paper/background?v=1" };

it("sends every part to a host with the Theme Studio", async () => {
  const fake = await connect(true);
  addImportedCustomTheme({ ...STUDIO, backgroundImage: HOSTED_IMAGE });
  await vi.waitFor(() => expect(stored(fake)).toHaveLength(1));
  expect(stored(fake)[0]).toMatchObject({ css: NEW_CSS, marks: STUDIO.marks, backgroundImage: HOSTED_IMAGE });
  expect(stored(fake)[0]?.variants?.dark).toMatchObject({ canvas: "#101010", marks: { intensity: "low" } });
  expect(getAppearancePaletteState().customThemes[0]).toMatchObject({ variantMarks: STUDIO.variantMarks, variants: STUDIO.variants });
});

it("keeps new parts on this device for an older host, which still takes every later theme", async () => {
  const fake = await connect(false);
  (fake as unknown as { appearanceUpdateRefusal: unknown }).appearanceUpdateRefusal = { message: "css", cssIncludes: "border-radius" };
  const { marks, backgroundImage, variantMarks } = STUDIO;
  setDeviceThemeExtras(STUDIO.id, { css: NEW_CSS, ...(marks ? { marks } : {}), ...(backgroundImage ? { backgroundImage } : {}), ...(variantMarks ? { variantMarks } : {}) });
  addImportedCustomTheme(STUDIO);
  await vi.waitFor(() => expect(stored(fake)).toHaveLength(1));
  for (const part of ["css", "marks", "backgroundImage"]) expect(stored(fake)[0]).not.toHaveProperty(part);
  expect(stored(fake)[0]?.variants?.dark).not.toHaveProperty("marks");

  expect(await addImportedCustomThemeThroughHost(PLAIN)).toBe("saved");
  expect(stored(fake).map((theme) => theme.id)).toEqual(["custom-paper", "custom-plain"]);

  // The host's own copy comes back without the parts. This device puts them back.
  fake.pushAppearance({ ...fake.getAppearance(), themeMode: "dark" });
  await vi.waitFor(() => expect(getAppearancePaletteState().customThemes).toHaveLength(2));
  expect(getAppearancePaletteState().customThemes[0]).toMatchObject({ css: NEW_CSS, marks: STUDIO.marks, variantMarks: STUDIO.variantMarks });
});

it("never stores or sends a preview, and a reload drops it", async () => {
  const fake = await connect(true);
  const before = JSON.stringify(localStorage);
  const frames = fake.received.length;
  setThemePreview(STUDIO);
  expect(shownCustomTheme()).toBe(STUDIO);
  expect(document.documentElement.getAttribute("data-theme-palette")).toBe(STUDIO.id);
  expect(JSON.stringify(localStorage)).toBe(before);
  expect(fake.received.length).toBe(frames);
  __resetAppearanceHostSyncForTests();
  expect(shownCustomTheme()).toBeNull();
});

it("shows no custom part in safe mode", async () => {
  document.documentElement.setAttribute("data-safe-appearance", "requested");
  setThemePreview(STUDIO);
  expect(shownCustomTheme()).toBeNull();
  expect(document.documentElement.hasAttribute("data-theme-palette")).toBe(false);
  document.documentElement.removeAttribute("data-safe-appearance");
});

it("keeps the colors when storage has no room for the CSS", () => {
  const set = Storage.prototype.setItem;
  vi.spyOn(Storage.prototype, "setItem").mockImplementation(function (this: Storage, key, value) {
    if (key === CUSTOM_THEMES_STORAGE_KEY && value.includes("border-radius")) throw new DOMException("full", "QuotaExceededError");
    set.call(this, key, value);
  });
  expect(addImportedCustomTheme(STUDIO)).toBe(true);
  expect(JSON.parse(localStorage.getItem(CUSTOM_THEMES_STORAGE_KEY)!)).toMatchObject([{ id: STUDIO.id, colors: STUDIO.colors }]);
});

it("saves the person's layout slots only on a host that takes them", async () => {
  const fake = await connect(true);
  fake.pushAppearance({ ...fake.getAppearance(), layout: { chatWidth: "wide" } });
  expect(await savePersonLayout({ sidebarRowSlots: { top: ["title"] } })).toBe(true);
  expect(fake.getAppearance().layout).toEqual({ chatWidth: "wide", sidebarRowSlots: { top: ["title"] } });
  for (const close of open.splice(0)) close();
  await connect(false);
  expect(await savePersonLayout({ sidebarRowSlots: {} })).toBe(false);
});

it("never sends an image address only this device can open, and keeps the image here", async () => {
  const fake = await connect(true);
  addImportedCustomTheme(STUDIO);
  await vi.waitFor(() => expect(stored(fake)).toHaveLength(1));
  expect(stored(fake)[0]).toMatchObject({ css: NEW_CSS, marks: STUDIO.marks });
  expect(stored(fake)[0]).not.toHaveProperty("backgroundImage");
  fake.pushAppearance({ ...fake.getAppearance(), themeMode: "dark" });
  await vi.waitFor(() => expect(getAppearancePaletteState().customThemes[0]?.backgroundImage).toEqual(STUDIO.backgroundImage));
});

it("moves to an older, empty host without sending CSS it refuses, and loses nothing", async () => {
  const newer = await connect(true);
  addImportedCustomTheme({ ...STUDIO, backgroundImage: HOSTED_IMAGE });
  await vi.waitFor(() => expect(stored(newer)).toHaveLength(1));
  // The newer host answers with the CSS, which says nothing about the next host.
  newer.pushAppearance({ ...newer.getAppearance(), themeMode: "light" });
  await vi.waitFor(() => expect(getAppearancePaletteState().customThemes[0]?.css).toBe(NEW_CSS));
  for (const close of open.splice(0)) close();
  const older = new FakeHost(demoWorld(), { connect: "open" });
  (older as unknown as { appearanceUpdateRefusal: unknown }).appearanceUpdateRefusal = { message: "css", cssIncludes: "border-radius" };
  await connect(false, older);
  await vi.waitFor(() => expect(stored(older).map((theme) => theme.id)).toEqual(["custom-paper"]));
  older.pushAppearance({ ...older.getAppearance(), themeMode: "dark" });
  await vi.waitFor(() => expect(getAppearancePaletteState().customThemes).toHaveLength(1));
  expect(getAppearancePaletteState().customThemes[0]).toMatchObject({ css: NEW_CSS, marks: STUDIO.marks });
});

it("keeps what another window of this device stored", () => {
  setDeviceThemeExtras("custom-a", { css: "a" });
  localStorage.setItem("goat2:theme-device-extras", JSON.stringify({ "custom-a": { css: "a" }, "custom-b": { css: "b" } }));
  setDeviceThemeExtras("custom-c", { css: "c" });
  expect(Object.keys(JSON.parse(localStorage.getItem("goat2:theme-device-extras")!))).toEqual(["custom-a", "custom-b", "custom-c"]);
});

it("gives an updated host the parts this device kept for it, then follows the host", async () => {
  const older = await connect(false);
  const { css: _css, backgroundImage: _image, variantMarks: _variant, ...marked } = STUDIO;
  addImportedCustomTheme(marked);
  await vi.waitFor(() => expect(stored(older)).toHaveLength(1));
  const record = { ...stored(older)[0], css: ".chat-markdown{color:#111111}" };
  for (const close of open.splice(0)) close();

  // The same record on the updated host, which already had CSS and never got the marks.
  const updated = new FakeHost(demoWorld(), { connect: "open" });
  updated.setAppearance({ ...older.getAppearance(), customThemes: [record] as never });
  await connect(true, updated);
  await vi.waitFor(() => expect(getAppearancePaletteState().customThemes[0]).toMatchObject({ css: record.css, marks: STUDIO.marks }));
  addImportedCustomTheme(PLAIN);
  await vi.waitFor(() => expect(stored(updated)[0]).toMatchObject({ marks: STUDIO.marks }));

  // Another device takes the marks away. This one does not bring them back.
  const { marks: _marks, ...unmarked } = stored(updated)[0]!;
  updated.pushAppearance({ ...updated.getAppearance(), customThemes: [unmarked] as never });
  await vi.waitFor(() => expect(getAppearancePaletteState().customThemes).toHaveLength(1));
  expect(getAppearancePaletteState().customThemes[0]).not.toHaveProperty("marks");
});
