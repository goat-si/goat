// @vitest-environment jsdom
// Live host appearance pushes (appearance_updated) reach the appearance store without echo writes or stale flips.
import type { ClientAppearanceSettings, EnvironmentThemeRecord } from "@goat2/contracts-rs";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { HostClient } from "./host/client.ts";
import type { AppearanceReadAnswer } from "@goat2/client";
import { demoWorld } from "./host/demoWorld.ts";
import { FakeHost } from "./host/fakeHost.ts";
import { memoryStorage } from "./host/outbox.ts";
import {
  __resetAppearancePrefsForTests,
  connectAppearanceHost,
  initializeAppearance,
} from "./hooks/useAppearancePrefs.ts";
import { __resetThemeStoreForTests, getThemeMode, setTheme, subscribeTheme } from "./hooks/useTheme.ts";
import {
  getAppearancePaletteState,
  setActiveThemePalette,
  subscribeAppearancePalette,
} from "./appearanceHostSync.ts";
import { __resetThemePaletteForTests } from "./appearanceThemeImport.ts";

const COBALT: EnvironmentThemeRecord = {
  id: "env-cobalt",
  label: "Cobalt Lab",
  appearance: "dark",
  colors: { canvas: "#0d1321", text: "#f0f4f8", accent: "#3b82f6" },
  updatedAt: "2026-12-01T00:00:00Z",
};

const BASE: ClientAppearanceSettings = { themeMode: "light", themeId: "ocean", customThemes: [] };

function installMatchMedia(): void {
  const mql = {
    matches: false,
    media: "(prefers-color-scheme: dark)",
    onchange: null,
    addEventListener: () => {},
    removeEventListener: () => {},
    addListener: () => {},
    removeListener: () => {},
    dispatchEvent: () => true,
  } as unknown as MediaQueryList;
  Object.defineProperty(window, "matchMedia", { configurable: true, writable: true, value: vi.fn(() => mql) });
}

/** The fake host answers on microtasks (latency 0), so draining them delivers every frame and its follow-ups. */
async function settle(): Promise<void> {
  for (let turn = 0; turn < 200; turn += 1) await Promise.resolve();
}

function appearanceFrames(fake: FakeHost, type: "read_appearance" | "update_appearance") {
  return fake.received.filter((frame) => (frame as { type?: string }).type === type);
}

const open: Array<{ stop: () => void; client: HostClient }> = [];

async function connected(initial: ClientAppearanceSettings) {
  const fake = new FakeHost(demoWorld(), { connect: "open" });
  fake.setAppearance(initial);
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
  const watch = vi.spyOn(client, "watchAppearance");
  const stop = connectAppearanceHost(client);
  open.push({ stop, client });
  await vi.waitFor(() => expect(getAppearancePaletteState().hostSyncStatus).toBe("synced"));
  return { fake, client, watch, stop };
}

beforeEach(() => {
  localStorage.clear();
  installMatchMedia();
  __resetThemeStoreForTests();
  __resetAppearancePrefsForTests();
  __resetThemePaletteForTests();
  initializeAppearance();
});

afterEach(() => {
  for (const { stop, client } of open.splice(0)) {
    stop();
    client.close();
  }
  vi.restoreAllMocks();
  localStorage.clear();
  __resetThemeStoreForTests();
  __resetAppearancePrefsForTests();
  __resetThemePaletteForTests();
});

describe("appearance host sync, live pushes", () => {
  it("applies a pushed appearance_updated to mode, palette, environment theme and machine color without writing it back", async () => {
    const { fake } = await connected(BASE);
    expect(getThemeMode()).toBe("light");
    expect(document.documentElement.getAttribute("data-theme-palette")).toBe("ocean");
    expect(getAppearancePaletteState().hostSyncStatus).toBe("synced");

    fake.pushAppearance({
      themeMode: "dark",
      themeId: "env-cobalt",
      customThemes: [],
      environmentTheme: COBALT,
      machineColor: { color: "#0169cc", label: "Studio Blue" },
    });
    await settle();

    expect(getThemeMode()).toBe("dark");
    expect(document.documentElement.classList.contains("dark")).toBe(true);
    expect(getAppearancePaletteState().activePaletteId).toBe("env-cobalt");
    expect(getAppearancePaletteState().environmentTheme?.id).toBe("env-cobalt");
    expect(document.documentElement.getAttribute("data-theme-palette")).toBe("env-cobalt");
    expect(document.documentElement.style.getPropertyValue("--goat2-machine-color")).toBe("#0169cc");
    expect(appearanceFrames(fake, "update_appearance")).toHaveLength(0);
  });

  it("does not notify listeners when the pushed value equals the current state", async () => {
    const { fake } = await connected({ ...BASE, environmentTheme: COBALT, machineColor: { color: "#0169cc" } });
    const paletteListener = vi.fn();
    const themeListener = vi.fn();
    const stopPalette = subscribeAppearancePalette(paletteListener);
    const stopTheme = subscribeTheme(themeListener);
    const before = getAppearancePaletteState();

    fake.pushAppearance({ ...BASE, environmentTheme: { ...COBALT, updatedAt: "2026-12-05T00:00:00Z" }, machineColor: { color: "#0169cc" } });
    await settle();

    expect(paletteListener).not.toHaveBeenCalled();
    expect(themeListener).not.toHaveBeenCalled();
    expect(getAppearancePaletteState()).toBe(before);
    expect(appearanceFrames(fake, "update_appearance")).toHaveLength(0);
    stopPalette();
    stopTheme();
  });

  it("never flips back to an older host value pushed while a local change is being saved", async () => {
    const { fake } = await connected(BASE);
    const seen: string[] = [];
    const stopPalette = subscribeAppearancePalette(() => {
      seen.push(getAppearancePaletteState().activePaletteId);
    });

    // Another window's change reaches the host first; this window's choice is written after it.
    fake.pushAppearance({ ...BASE, themeId: "ocean", machineColor: { color: "#cc3301" } });
    expect(setActiveThemePalette("ember")).toBe(true);
    await settle();

    expect(seen).not.toContain("ocean");
    expect(getAppearancePaletteState().activePaletteId).toBe("ember");
    expect(fake.getAppearance().themeId).toBe("ember");
    // The other window's machine color, which this window did not touch, still arrives.
    expect(getAppearancePaletteState().machineColor?.color).toBe("#cc3301");
    expect(appearanceFrames(fake, "update_appearance")).toHaveLength(1);
    stopPalette();
  });

  it("lets a host change written after the local save win once local saves settle", async () => {
    const { fake } = await connected(BASE);
    expect(setActiveThemePalette("ember")).toBe(true);
    // An agent sets a theme right after this window's write: the host keeps the agent's value.
    fake.pushAppearance({ ...BASE, themeId: "grove" });
    await settle();

    expect(fake.getAppearance().themeId).toBe("grove");
    expect(getAppearancePaletteState().activePaletteId).toBe("grove");
    expect(document.documentElement.getAttribute("data-theme-palette")).toBe("grove");
    expect(appearanceFrames(fake, "update_appearance")).toHaveLength(1);
  });

  it("keeps a local theme mode change against the echo of its own save", async () => {
    const { fake } = await connected(BASE);
    expect(setTheme("dark")).toBe(true);
    await settle();
    expect(getThemeMode()).toBe("dark");
    expect(fake.getAppearance().themeMode).toBe("dark");
    expect(appearanceFrames(fake, "update_appearance")).toHaveLength(1);
  });

  it("stops listening when the window disconnects from the host", async () => {
    const { fake, watch, stop } = await connected(BASE);
    expect(watch).toHaveBeenCalledTimes(1);
    const unwatch = watch.mock.results[0]!.value as () => void;
    expect(typeof unwatch).toBe("function");

    stop();
    fake.pushAppearance({ ...BASE, themeMode: "dark", themeId: "grove" });
    await settle();

    expect(getThemeMode()).toBe("light");
    expect(getAppearancePaletteState().activePaletteId).toBe("ocean");
    expect(getAppearancePaletteState().hostSyncStatus).toBe("local");
  });

  it("stops listening when the connection drops and listens again after a fresh read on reconnect", async () => {
    const { fake, watch } = await connected(BASE);
    expect(watch).toHaveBeenCalledTimes(1);
    fake.drop();
    await vi.waitFor(() => expect(getAppearancePaletteState().hostSyncStatus).toBe("local"));

    // Changed on the host while this window was away; the reconnect read brings it in.
    fake.setAppearance({ ...BASE, themeId: "grove" });
    fake.reconnect();
    await vi.waitFor(() => expect(getAppearancePaletteState().activePaletteId).toBe("grove"));
    expect(watch).toHaveBeenCalledTimes(2);

    fake.pushAppearance({ ...BASE, themeMode: "dark", themeId: "grove" });
    await settle();
    expect(getThemeMode()).toBe("dark");
    expect(appearanceFrames(fake, "update_appearance")).toHaveLength(0);
  });

  it("stops listening when the host withdraws appearanceSync", async () => {
    const { fake, watch } = await connected(BASE);
    expect(watch).toHaveBeenCalledTimes(1);

    fake.setAppearanceSyncSupported(false);
    await settle();
    expect(getAppearancePaletteState().hostSyncStatus).toBe("unsupported");

    fake.pushAppearance({ ...BASE, themeMode: "dark", themeId: "grove" });
    await settle();
    expect(getThemeMode()).toBe("light");
    expect(getAppearancePaletteState().activePaletteId).toBe("ocean");
  });

  it("never listens to a host that does not advertise appearanceSync", async () => {
    const fake = new FakeHost(demoWorld(), { connect: "open" });
    fake.setAppearanceSyncSupported(false);
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
    const watch = vi.spyOn(client, "watchAppearance");
    open.push({ stop: connectAppearanceHost(client), client });
    await vi.waitFor(() => expect(getAppearancePaletteState().hostSyncStatus).toBe("unsupported"));
    await settle();

    expect(watch).not.toHaveBeenCalled();
    expect(appearanceFrames(fake, "read_appearance")).toHaveLength(0);
    expect(getAppearancePaletteState().hostSyncStatus).toBe("unsupported");
  });

  describe("a push that lands while a read is in flight", () => {
    const DUSK: EnvironmentThemeRecord = {
      id: "custom-dusk",
      label: "Dusk",
      appearance: "dark",
      colors: { canvas: "#101014", text: "#f5f5f5" },
      updatedAt: "2026-12-08T00:00:00Z",
    };

    /** Connects with the first read held open; returns a function that answers it with `value`. */
    async function connectedWithHeldRead(initial: ClientAppearanceSettings = BASE) {
      const fake = new FakeHost(demoWorld(), { connect: "open" });
      fake.setAppearance(initial);
      const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
      let answerRead: ((answer: AppearanceReadAnswer) => void) | null = null;
      const read = vi.spyOn(client, "readAppearance").mockImplementationOnce(
        () => new Promise<AppearanceReadAnswer>((resolve) => { answerRead = resolve; }),
      );
      open.push({ stop: connectAppearanceHost(client), client });
      await vi.waitFor(() => expect(answerRead).not.toBeNull());
      return { fake, read, answer: (value: ClientAppearanceSettings) => answerRead!({ ok: true, value }) };
    }

    it("ends on the host's newer value when that push arrives before an older read answer", async () => {
      const { fake, read, answer } = await connectedWithHeldRead();
      // Another window adds a theme and picks it after the host took the snapshot for this read but before
      // this window received the answer: the push overtakes the older answer.
      const newer: ClientAppearanceSettings = { ...BASE, themeId: "custom-dusk", customThemes: [DUSK] };
      fake.pushAppearance(newer);
      await settle();
      answer(BASE);

      await vi.waitFor(() => expect(getAppearancePaletteState().activePaletteId).toBe("custom-dusk"));
      expect(getAppearancePaletteState().customThemes.map((theme) => theme.id)).toEqual(["custom-dusk"]);
      expect(read).toHaveBeenCalledTimes(2);
      expect(appearanceFrames(fake, "update_appearance")).toHaveLength(0);

      // A later local choice keeps the other window's theme on the host.
      expect(setActiveThemePalette("ember")).toBe(true);
      await settle();
      expect(fake.getAppearance().themeId).toBe("ember");
      expect(fake.getAppearance().customThemes?.map((theme) => theme.id)).toEqual(["custom-dusk"]);
    });

    it("reads nothing more when the push equals the read answer", async () => {
      const { fake, read, answer } = await connectedWithHeldRead();
      fake.pushAppearance(BASE);
      await settle();
      answer(BASE);
      await vi.waitFor(() => expect(getAppearancePaletteState().hostSyncStatus).toBe("synced"));
      await settle();

      expect(read).toHaveBeenCalledTimes(1);
      expect(getAppearancePaletteState().activePaletteId).toBe("ocean");
    });

    it("never uploads this window's cached appearance over another window's change on a stale pristine first answer", async () => {
      // This window has a cached palette and mode, so a pristine host would get them on the first sync.
      expect(setTheme("grove")).toBe(true);
      expect(setTheme("dark")).toBe(true);
      const pristine: ClientAppearanceSettings = { themeMode: "system", customThemes: [] };
      const { fake, read, answer } = await connectedWithHeldRead(pristine);
      // Another window imports a theme after the host took the snapshot for this read; its push arrives first.
      const other: ClientAppearanceSettings = { themeMode: "system", themeId: "custom-dusk", customThemes: [DUSK] };
      fake.pushAppearance(other);
      await settle();
      answer(pristine);

      await vi.waitFor(() => expect(getAppearancePaletteState().activePaletteId).toBe("custom-dusk"));
      await settle();
      expect(read).toHaveBeenCalledTimes(2);
      expect(appearanceFrames(fake, "update_appearance")).toHaveLength(0);
      expect(fake.getAppearance().customThemes?.map((theme) => theme.id)).toEqual(["custom-dusk"]);
      expect(fake.getAppearance().themeId).toBe("custom-dusk");
    });
  });
});
