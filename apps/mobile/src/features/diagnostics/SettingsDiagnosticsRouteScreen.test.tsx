// @vitest-environment jsdom
import { RegistryProvider } from "@effect/atom-react";
import { act } from "react";
import type { ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vite-plus/test";

const files = vi.hoisted(() => new Map<string, string>());
const updates = vi.hoisted(() => ({ isEnabled: false, entries: [] as unknown[], fails: false }));
const copied = vi.hoisted(() => [] as string[]);

vi.mock("expo-file-system", () => {
  class File {
    readonly uri: string;
    constructor(...parts: ReadonlyArray<string | { readonly uri: string }>) {
      this.uri = parts.map((part) => (typeof part === "string" ? part : part.uri)).join("/");
    }
    get exists() {
      return files.has(this.uri);
    }
    textSync() {
      const text = files.get(this.uri);
      if (text === undefined) throw new Error("missing file");
      if (text === "<unreadable>") throw new Error("permission denied");
      return text;
    }
    writeSync(text: string) {
      files.set(this.uri, text);
    }
  }
  return { File, Paths: { cache: { uri: "cache" } } };
});
vi.mock("expo-updates", () => ({
  get isEnabled() {
    return updates.isEnabled;
  },
  readLogEntriesAsync: async () => {
    if (updates.fails) throw new Error("log store closed");
    return updates.entries;
  },
}));
vi.mock("expo-application", () => ({ nativeBuildVersion: "29947809" }));
vi.mock("expo-constants", () => ({ default: { expoConfig: { version: "1.0.0" } } }));
vi.mock("react-native", () => ({
  View: (props: { readonly children?: ReactNode }) => <div>{props.children}</div>,
}));
vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 0, bottom: 0, left: 0, right: 0 }),
}));
vi.mock("../../components/ui/AppActivityIndicator", () => ({ AppActivityIndicator: () => null }));
vi.mock("../../components/ui/ScreenScrollView", () => ({
  ScreenScrollView: (props: { readonly children?: ReactNode }) => <div>{props.children}</div>,
}));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("../../components/ui/Button", () => ({ Button: () => null }));
vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: { readonly children?: ReactNode }) => <span>{props.children}</span>,
}));
vi.mock("../../lib/copyTextWithHaptic", () => ({
  tryCopyTextWithHaptic: async (text: string) => {
    copied.push(text);
    return true;
  },
}));
vi.mock("../settings/components/SettingsActionRow", () => ({
  SettingsActionRow: (props: { readonly label: string; readonly onPress: () => void }) => (
    <button type="button" onClick={props.onPress}>
      {props.label}
    </button>
  ),
}));
vi.mock("../settings/components/SettingsScreen", () => ({
  SettingsScreen: (props: { readonly children?: ReactNode }) => <div>{props.children}</div>,
}));
vi.mock("../settings/components/SettingsSection", () => ({
  SettingsSection: (props: { readonly title: string; readonly children?: ReactNode }) => (
    <section>
      <h2>{props.title}</h2>
      {props.children}
    </section>
  ),
}));
vi.mock("./ThreadStreamsSection", () => ({
  ThreadStreamsSection: () => null,
  useThreadStreamDiagnostics: () => [],
}));

beforeEach(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  vi.resetModules();
  files.clear();
  copied.length = 0;
  updates.isEnabled = false;
  updates.entries = [];
  updates.fails = false;
});

afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
});

async function renderScreen() {
  // The screen reads Updates.isEnabled when it loads: import it after a test sets the flag.
  const { SettingsDiagnosticsRouteScreen } = await import("./SettingsDiagnosticsRouteScreen");
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(async () =>
    root.render(
      <RegistryProvider>
        <SettingsDiagnosticsRouteScreen />
      </RegistryProvider>,
    ),
  );
  await act(async () => {});
  return { container, unmount: () => act(async () => root.unmount()) };
}

it("lists a JavaScript error that closed the app after launch, from the device's fatal error log", async () => {
  files.set(
    "cache/fatal-js-errors.json",
    JSON.stringify([
      {
        timestamp: Date.now() - 60_000,
        message: "TypeError: Cannot read property 'uri' of undefined",
        stack:
          "TypeError: Cannot read property 'uri' of undefined\n    at handleCameraResult (address at index.bundle:1:2345)",
      },
    ]),
  );

  const screen = await renderScreen();

  expect(screen.container.textContent).toContain(
    "TypeError: Cannot read property 'uri' of undefined",
  );
  expect(screen.container.textContent).toContain("handleCameraResult");
  expect(screen.container.textContent).not.toContain("Crash log unavailable");
  await screen.unmount();
});

it("says no crash is recorded when neither log holds one", async () => {
  const screen = await renderScreen();

  expect(screen.container.textContent).toContain("No crashes recorded");
  await screen.unmount();
});

it("says the crash log is unavailable when the app's log cannot be read", async () => {
  files.set("cache/fatal-js-errors.json", "<unreadable>");

  const screen = await renderScreen();

  expect(screen.container.textContent).toContain("Crash log unavailable");
  expect(screen.container.textContent).not.toContain("No crashes recorded");
  await screen.unmount();
});


it("shows and copies an expo-updates launch crash with the pairing link in it redacted", async () => {
  updates.isEnabled = true;
  updates.entries = [
    {
      timestamp: Date.now() - 1_000,
      code: "JSRuntimeError",
      level: "fatal",
      message:
        "ErrorRecovery fatal exception: \nDescription: Unhandled JS Exception: Error: pairing failed for goat2://pair?pairingUrl=https%3A%2F%2Fh%2Fpair%23token%3Dlaunch-secret\n    at pair (address at index.bundle:1:9)",
    },
  ];

  const screen = await renderScreen();
  expect(screen.container.textContent).toContain("Error: pairing failed for goat2://pair?pairingUrl=***");
  expect(screen.container.textContent).not.toContain("launch-secret");

  const copy = [...screen.container.querySelectorAll("button")].find(
    (button) => button.textContent === "Copy crash report",
  );
  await act(async () => copy?.click());
  expect(copied).toHaveLength(1);
  expect(copied[0]).toContain("pairingUrl=***");
  expect(copied[0]).not.toContain("launch-secret");
  await screen.unmount();
});

it("says the launch crash log could not be read when expo-updates fails, not that it is store-only", async () => {
  updates.isEnabled = true;
  updates.fails = true;
  vi.spyOn(console, "warn").mockImplementation(() => {});

  const screen = await renderScreen();

  expect(screen.container.textContent).toContain("No crashes recorded");
  expect(screen.container.textContent).toContain("The launch crash log could not be read.");
  expect(screen.container.textContent).not.toContain("store and TestFlight");
  await screen.unmount();
});

