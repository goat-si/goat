import { RegistryContext, useAtomValue } from "@effect/atom-react";
import * as Cause from "effect/Cause";
import * as Option from "effect/Option";
import { AsyncResult, type Atom } from "effect/reactivity";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

const alertSpy = vi.hoisted(() => vi.fn());
const commandCalls = vi.hoisted(
  () => [] as Array<{ readonly command: unknown; readonly args: unknown }>,
);
// What the next command answers; null answers Success.
const nextCommandResult = vi.hoisted(() => ({ value: null as null | object }));
// When set, the next command waits for it before it answers: a save still on its way.
const nextCommandGate = vi.hoisted(() => ({ value: null as null | Promise<void> }));
// What this phone's preferences store holds, so a test reads what a switch saved.
const storedPreferences = vi.hoisted(() => ({ value: {} as Record<string, unknown> }));
// Replaces fields of the GOAT Bot home settings for one test (unsupported machines, nothing paired).
const homeOverride = vi.hoisted(() => ({ value: null as null | Record<string, unknown> }));

// S5c-C2: Backup models reads the session's goat2 methods; MobileBackupModelsSection.test covers it.
vi.mock("./MobileBackupModelsSection", () => ({ MobileBackupModelsSection: () => null }));
// Proactive Bot settings reads and writes via proactiveClient; MobileProactiveBotSection.test covers it.
vi.mock("./MobileProactiveBotSection", () => ({ MobileProactiveBotSection: () => null }));
vi.mock("../goat-bot/GoatBotFace", () => ({ GoatBotFace: () => null, GoatBotFaceAvatar: () => null }));
vi.mock("../goat-bot/MobileBotFacePreset", async () => {
  const { SHAPES } = await import("@goat2/bot-face/shapes");
  return {
    MobileBotFacePreset: () => null,
    mobileBotShape: (value: string) => (Object.hasOwn(SHAPES, value) ? value : null),
  };
});
// The avatar picker's upload and AI actions reach the Pen tunnel and Expo's runtime; this screen test covers the
// profile rows, so the sheet gets no avatar actions (its picker hides the Upload and AI tabs without them).
vi.mock("../goat-bot/useMobileBotAvatarActions", () => ({ useMobileBotAvatarActions: () => undefined }));
vi.mock("../goat-bot/useMobileGoatBotMemberModel", () => ({ useMobileGoatBotColorEditable: () => false }));
// The bot sheet's face presets draw with react-native-svg, which needs the real react-native.
vi.mock("react-native-svg", () => ({ default: () => null, Path: () => null }));
vi.mock("uniwind", () => ({ withUniwind: <T,>(component: T) => component }));
// A new bot's random starting face comes from expo-crypto, which needs Expo's runtime.
vi.mock("../../lib/uuid", () => ({ uuidv4: () => "00000000-0000-4000-8000-000000000000" }));
vi.mock("../../components/ui/Dialog", () => ({
  alert: alertSpy,
}));
vi.mock("../../components/ui/AppText", () => ({
  AppText: ({ children, accessibilityRole }: { children?: ReactNode; accessibilityRole?: string }) => (
    <span role={accessibilityRole}>{children}</span>
  ),
}));
vi.mock("react-native", () => ({
  Alert: { alert: alertSpy },
  Platform: { OS: "ios" },
  Modal: ({ children }: { children?: ReactNode }) => <div role="dialog">{children}</div>,
  View: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  ScrollView: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Switch: ({
    accessibilityLabel,
    value,
    disabled,
    onValueChange,
  }: {
    accessibilityLabel?: string;
    value?: boolean;
    disabled?: boolean;
    onValueChange?: (next: boolean) => void;
  }) => (
    <input
      type="checkbox"
      role="switch"
      aria-label={accessibilityLabel}
      checked={Boolean(value)}
      disabled={disabled}
      onChange={(event) => onValueChange?.(event.target.checked)}
    />
  ),
  Text: (props: { children?: ReactNode; accessibilityElementsHidden?: boolean }) => (
    <span aria-hidden={props.accessibilityElementsHidden}>{props.children}</span>
  ),
  TextInput: (props: {
    accessibilityLabel: string;
    value: string;
    onChangeText: (text: string) => void;
  }) => (
    <input
      aria-label={props.accessibilityLabel}
      value={props.value}
      onChange={(event) => props.onChangeText(event.target.value)}
    />
  ),
  Pressable: (props: {
    children?: ReactNode;
    onPress?: () => void;
    disabled?: boolean;
    accessibilityLabel?: string;
    accessibilityValue?: { text?: string };
  }) => (
    <button
      onClick={props.onPress}
      disabled={props.disabled}
      aria-label={props.accessibilityLabel}
      aria-valuetext={props.accessibilityValue?.text}
    >
      {props.children}
    </button>
  ),
}));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("../../state/session", () => ({ useEnvironmentScope: () => true }));
vi.mock("../../components/ui/ScreenScrollView", () => ({
  ScreenScrollView: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
}));
vi.mock("./components/SettingsScreen", () => ({
  SettingsScreen: ({ children }: { children?: ReactNode }) => <main>{children}</main>,
}));
vi.mock("./components/SettingsSection", () => ({
  SettingsSection: ({ title, children }: { title?: string; children?: ReactNode }) => (
    <section aria-label={title}>{children}</section>
  ),
}));
vi.mock("./components/SettingsChoiceRow", () => ({
  SettingsChoiceRow: (props: { label: string; disabled?: boolean; onPress?: () => void }) => (
    <button
      data-choice-row
      aria-label={props.label}
      disabled={props.disabled}
      onClick={props.onPress}
    />
  ),
}));
vi.mock("./components/SettingsSwitchRow", () => ({
  SettingsSwitchRow: (props: {
    label: string;
    value: boolean;
    disabled?: boolean;
    onValueChange: (value: boolean) => void;
  }) => (
    <input
      type="checkbox"
      aria-label={props.label}
      checked={props.value}
      disabled={props.disabled}
      onChange={(event) => props.onValueChange(event.target.checked)}
    />
  ),
}));
// A row reads as its label and value, as a screen reader says it.
vi.mock("./components/SettingsRow", () => ({
  SettingsRow: (props: {
    icon?: string;
    label: string;
    value?: string;
    disabled?: boolean;
    onPress?: () => void;
  }) => (
    <button
      data-settings-row
      data-icon={props.icon}
      aria-label={[props.label, props.value].filter(Boolean).join(", ")}
      disabled={props.disabled}
      onClick={props.onPress}
    />
  ),
}));
vi.mock("@goat2/client-runtime/state/runtime", async (original) => ({
  ...(await original<typeof import("@goat2/client-runtime/state/runtime")>()),
  runAtomCommand: async (_registry: unknown, command: unknown, args: unknown) => {
    commandCalls.push({ command, args });
    const gate = nextCommandGate.value;
    nextCommandGate.value = null;
    if (gate !== null) await gate;
    const result = nextCommandResult.value ?? { _tag: "Success", value: undefined };
    nextCommandResult.value = null;
    return result;
  },
}));
// The app's real preference state over an in-memory store: the same atoms Thread behavior and the
// thread list read, so a switch here and there is one value.
vi.mock("expo-secure-store", () => ({ getItemAsync: vi.fn(), setItemAsync: vi.fn() }));
vi.mock("../../lib/runtime", async () => {
  const Layer = await import("effect/Layer");
  return { runtime: { runPromise: vi.fn() }, layer: Layer.empty };
});
vi.mock("../../state/preferences", async () => {
  const actual =
    await vi.importActual<typeof import("../../state/preferences")>("../../state/preferences");
  const Effect = await import("effect/Effect");
  const Layer = await import("effect/Layer");
  const { Atom } = await import("effect/reactivity");
  const { MobilePreferencesStore } = await import("../../persistence/mobile-preferences");
  const save = (patch: Record<string, unknown>) =>
    Effect.sync(() => (storedPreferences.value = { ...storedPreferences.value, ...patch }));
  const state = actual.createMobilePreferencesState(
    Atom.runtime(
      Layer.succeed(
        MobilePreferencesStore,
        MobilePreferencesStore.of({
          load: Effect.sync(() => storedPreferences.value),
          savePatch: save,
          update: (transform) => save(transform(storedPreferences.value)),
        }),
      ),
    ),
  );
  return {
    ...actual,
    mobilePreferencesState: state,
    mobilePreferencesAtom: state.preferencesAtom,
    updateMobilePreferencesAtom: state.updatePreferencesAtom,
  };
});
// One registry for the app and the screen, so a Save reads the same connection the screen shows.
vi.mock("../../state/atom-registry", async () => {
  const { AtomRegistry } = await import("effect/reactivity");
  return { appAtomRegistry: AtomRegistry.make() };
});
// The app's computers: "env", the GOAT Bot home, is listed.
vi.mock("../../connection/catalog", async () => {
  const { Atom } = await import("effect/reactivity");
  return {
    environmentCatalog: {
      catalogValueAtom: Atom.make<unknown>({ isReady: true, entries: new Map([["env", {}]]) }),
    },
  };
});
// Each computer's presentation, as the app derives it: its connection and what its server supports.
vi.mock("../../state/presentation", async () => {
  const { Atom } = await import("effect/reactivity");
  const { useAtomValue } = await import("@effect/atom-react");
  const presentationsAtom = Atom.make(new Map<string, { connection: { phase: string } }>());
  const presentationAtom = Atom.family((id: string) =>
    Atom.make((get) => get(presentationsAtom).get(id) ?? null),
  );
  return {
    environmentPresentations: { presentationsAtom, presentationAtom },
    useEnvironmentPresentation: (id: string | null) => ({
      isReady: true,
      presentation: useAtomValue(id === null ? Atom.make(null) : presentationAtom(id)),
    }),
  };
});
vi.mock("../../state/environments", async () => {
  const { environmentPresentations } = await import("../../state/presentation");
  return {
    useEnvironments: () => ({
      presentationById: useAtomValue(environmentPresentations.presentationsAtom),
    }),
  };
});
// The roster's bot-list read of "env", deleted members included, which every reader of a computer
// must share; any other computer or input is a read nobody answers. And the permission to edit bots.
vi.mock("../../state/channels", async () => {
  const { Atom, AsyncResult } = await import("effect/reactivity");
  const read = Atom.make<AsyncResult.AsyncResult<unknown, unknown>>(AsyncResult.initial());
  const unanswered = Atom.make<AsyncResult.AsyncResult<unknown, unknown>>(AsyncResult.initial());
  const mayEdit = Atom.make(true);
  const allowed = { permissionAtom: () => Atom.make(true) };
  return {
    channelEnvironment: {
      listBots: (args: { environmentId: string; input: Record<string, unknown> }) =>
        args.environmentId === "env" &&
        Object.keys(args.input).length === 1 &&
        args.input.includeDeleted === true
          ? read
          : unanswered,
      updateBot: { permissionAtom: () => mayEdit },
      createBot: allowed,
      setBotHidden: allowed,
      deleteBot: { kind: "deleteBot" },
      restoreBot: { kind: "restoreBot" },
    },
  };
});
vi.mock("../goat-bot/openAsksRead", async () => {
  const { Atom, AsyncResult } = await import("effect/reactivity");
  const idle = Atom.make(AsyncResult.initial());
  return { openAsks: () => idle };
});
// The home is claimed on "env" and connected while its presentation says so.
vi.mock("../goat-bot/useMobileGoatBotHomeSettings", async () => {
  const { environmentPresentations } = await import("../../state/presentation");
  return {
    useMobileGoatBotHomeSettings: () => {
      const presentation = useAtomValue(environmentPresentations.presentationsAtom).get(
        "env" as never,
      );
      return {
        supported: true,
        resolution: {
          state: "claimed",
          claim: { environmentId: "env" },
          homeKnown: true,
          homeConnected: presentation?.connection.phase === "connected",
        },
        targets: [],
        environments: [{ environmentId: "env", label: "Studio" }],
        writableIds: new Set(["env"]),
        busy: false,
        error: null,
        changeHome: () => {},
        ...homeOverride.value,
      };
    },
  };
});
// The home's server config as this phone last loaded it, or null when it never loaded one.
vi.mock("../goat-bot/useMobileGoatBotModel", async () => {
  const { Atom } = await import("effect/reactivity");
  const config = Atom.make<object | null>(null);
  const save = vi.fn((_patch: object) => Promise.resolve(true));
  return {
    useMobileGoatBotModel: Object.assign(
      (_environmentId: string | null, canWrite: boolean) => {
        const loaded = useAtomValue(config);
        if (loaded === null) return null;
        return { ...loaded, saving: false, error: null, allowed: canWrite, save };
      },
      { config, save },
    ),
  };
});

import { environmentPresentations } from "../../state/presentation";
import { appAtomRegistry } from "../../state/atom-registry";
import { channelEnvironment } from "../../state/channels";
import {
  followKeptPerComputerCatalog,
  resetKeptPerComputerForTests,
} from "../goat-bot/useKeptPerComputer";
import { SettingsGoatBotRouteScreen } from "./SettingsGoatBotRouteScreen";
import { useMobileGoatBotModel } from "../goat-bot/useMobileGoatBotModel";
import { mobilePreferencesAtom, updateMobilePreferencesAtom } from "../../state/preferences";

const presentationsAtom = environmentPresentations.presentationsAtom as unknown as Atom.Writable<
  ReadonlyMap<string, object>
>;
const botListAtom = channelEnvironment.listBots({
  environmentId: "env" as never,
  input: { includeDeleted: true },
}) as unknown as Atom.Writable<AsyncResult.AsyncResult<unknown, unknown>>;
const mayEditAtom = channelEnvironment.updateBot.permissionAtom(
  "env" as never,
) as unknown as Atom.Writable<boolean>;
const model = useMobileGoatBotModel as unknown as {
  config: Atom.Writable<object | null>;
  save: ReturnType<typeof vi.fn>;
};
const configAtom = model.config;
const config = {
  settings: { goatBotSessionRouting: "session", channelAutoPlacement: true },
  state: {
    summaryLabel: "Automatic",
    automaticDescription: "gpt-5",
    separate: false,
    choices: [
      {
        key: "codex:fast",
        label: "Fast",
        providerLabel: "Codex",
        instanceId: "codex",
        model: "fast",
      },
    ],
  },
};
const capabilities: Record<string, boolean> = {
  goatBotProfiles: true,
  goatBotProfileEdit: true,
  goatBotMembers: true,
};
const home = (phase: string, failure?: { kind: string; reason: string }) =>
  new Map([
    ["env", { connection: { phase, failure }, serverConfig: { environment: { capabilities } } }],
  ]);
const main = {
  botId: "main",
  role: "main",
  name: "Scout",
  avatar: "🐐",
  purpose: "Watches CI",
  color: null,
  hidden: false,
  state: "active",
  defaultModelSelection: null,
};
const botList = { bots: [main] };
const refused = { _tag: "EnvironmentAuthorizationError", message: "Not allowed." };

/** Settings > GOAT Bot with its home "Studio" connected and the bot list not yet answered. */
async function settings(loaded: object | null = null) {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  resetKeptPerComputerForTests();
  const registry = appAtomRegistry;
  delete capabilities.goatBotMemoryIsolation;
  nextCommandResult.value = null;
  registry.set(presentationsAtom, home("connected"));
  // Before following, so the last test's refusal does not start this computer over.
  const stop = followKeptPerComputerCatalog(registry);
  registry.set(botListAtom, AsyncResult.initial());
  registry.set(mayEditAtom, true);
  registry.set(configAtom, loaded);
  model.save.mockClear();
  alertSpy.mockClear();
  commandCalls.length = 0;
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  await act(async () =>
    root.render(
      <RegistryContext value={registry}>
        <SettingsGoatBotRouteScreen />
      </RegistryContext>,
    ),
  );
  const row = () => container.querySelector<HTMLButtonElement>("[data-settings-row]");
  const save = () => container.querySelector<HTMLButtonElement>('button[aria-label="Save"]');
  const modelRow = () =>
    container.querySelector<HTMLButtonElement>('[data-settings-row][aria-label^="GOAT Bot model"]');
  return {
    /** The Profile row as it reads, or null when there is none. */
    get row() {
      return row()?.getAttribute("aria-label") ?? null;
    },
    /** The GOAT Bot model row as it reads and whether it is off, or null when there is none. */
    get modelRow() {
      const found = modelRow();
      return found ? { label: found.getAttribute("aria-label"), disabled: found.disabled } : null;
    },
    get modelRowIcon() {
      return modelRow()?.getAttribute("data-icon") ?? null;
    },
    rowByLabel: (label: string) => {
      const found = container.querySelector<HTMLButtonElement>(
        `[data-settings-row][aria-label="${label}"]`,
      );
      return found
        ? { label: found.getAttribute("aria-label"), disabled: found.disabled, icon: found.getAttribute("data-icon") }
        : null;
    },
    /** Every settings row as a screen reader says it. */
    get rowLabels() {
      return [...container.querySelectorAll("[data-settings-row]")].map(
        (found) => found.getAttribute("aria-label") ?? "",
      );
    },
    pressRowByLabel: (label: string) =>
      act(async () => {
        container
          .querySelector<HTMLButtonElement>(`[data-settings-row][aria-label="${label}"]`)
          ?.click();
      }),
    /** The open model picker's choices, empty when it is closed. */
    get choices() {
      return [...container.querySelectorAll("[data-choice-row]")].map((choice) =>
        choice.getAttribute("aria-label"),
      );
    },
    get titles() {
      return [...container.querySelectorAll("section")].map((section) =>
        section.getAttribute("aria-label"),
      );
    },
    /** A switch's state, or null when it is not shown. */
    toggle: (label: string) => {
      const found = container.querySelector<HTMLInputElement>(`input[aria-label="${label}"]`);
      return found ? { checked: found.checked, disabled: found.disabled } : null;
    },
    /** Whether a screen reader reaches the text before the section with that title. */
    readsBefore: (text: string, title: string) => {
      const line = [...container.querySelectorAll("span")].find(
        (span) => span.textContent === text,
      );
      const section = container.querySelector(`section[aria-label="${title}"]`);
      return (
        line !== undefined &&
        section !== null &&
        (line.compareDocumentPosition(section) & Node.DOCUMENT_POSITION_FOLLOWING) !== 0
      );
    },
    get sheetOpen() {
      return container.querySelector('[role="dialog"]') !== null;
    },
    get purpose() {
      return container.querySelector<HTMLInputElement>('[aria-label="Purpose"]')?.value ?? null;
    },
    get saveEnabled() {
      return save() !== null && !save()!.disabled;
    },
    /** What a screen reader says with Save, after its name, or null. */
    get saveValue() {
      return save()?.getAttribute("aria-valuetext") ?? null;
    },
    /** Everything the page reads, in order. */
    get text() {
      return container.textContent ?? "";
    },
    /** Each place the text shows on screen, and whether a screen reader skips it. */
    shown: (text: string) =>
      [...container.querySelectorAll("span")]
        .filter((span) => span.textContent === text)
        .map((span) => ({ hiddenFromReader: span.getAttribute("aria-hidden") === "true" })),
    answer: (result: AsyncResult.AsyncResult<unknown, unknown>) =>
      act(async () => registry.set(botListAtom, result)),
    /** The answer reaches the store; the screen has not rendered it yet. */
    answerNow: (result: AsyncResult.AsyncResult<unknown, unknown>) =>
      registry.set(botListAtom, result),
    /** The computer drops in the store; the screen has not rendered it yet. */
    dropNow: () => registry.set(presentationsAtom, home("offline")),
    flip: (label: string) =>
      act(async () =>
        container.querySelector<HTMLInputElement>(`input[aria-label="${label}"]`)?.click(),
      ),
    choose: (label: string) =>
      act(async () =>
        container
          .querySelector<HTMLButtonElement>(`[data-choice-row][aria-label="${label}"]`)
          ?.click(),
      ),
    get saves() {
      return model.save.mock.calls.length;
    },
    openRow: () => act(async () => row()?.click()),
    openModel: () => act(async () => modelRow()?.click()),
    typePurpose: (value: string) =>
      act(async () => {
        const field = container.querySelector<HTMLInputElement>('[aria-label="Purpose"]')!;
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(
          field,
          value,
        );
        field.dispatchEvent(new Event("input", { bubbles: true }));
      }),
    drop: () => act(async () => registry.set(presentationsAtom, home("offline"))),
    reconnect: () => act(async () => registry.set(presentationsAtom, home("connected"))),
    /** The next connection attempt is refused: this phone's credential no longer works there. */
    refuseConnection: () =>
      act(async () =>
        registry.set(
          presentationsAtom,
          home("error", { kind: "blocked", reason: "authentication" }),
        ),
      ),
    /** The read idled out while the computer was away: the next one starts with no answer. */
    forgetRead: () => act(async () => registry.set(botListAtom, AsyncResult.initial())),
    deny: () => act(async () => registry.set(mayEditAtom, false)),
    [Symbol.asyncDispose]: async () => {
      await act(async () => root.unmount());
      container.remove();
      stop();
    },
  };
}

it("offline, the Profile row keeps the main bot's name it last read, reads Offline and does not open", async () => {
  await using screen = await settings();
  await screen.answer(AsyncResult.success(botList));
  expect(screen.row).toBe("🐐 Scout, Edit");
  await screen.drop();
  expect(screen.row).toBe("🐐 Scout, Offline");
  await screen.openRow();
  expect(screen.sheetOpen).toBe(false);
});

it("an Edit sheet open when the computer drops stays open with its typed change and Save off with the reason said once, and Save comes back on reconnect", async () => {
  await using screen = await settings();
  await screen.answer(AsyncResult.success(botList));
  await screen.openRow();
  await screen.typePurpose("Keeps an eye on the release");
  expect(screen.saveEnabled).toBe(true);
  expect(screen.saveValue).toBe(null);
  await screen.drop();
  expect(screen.sheetOpen).toBe(true);
  expect(screen.purpose).toBe("Keeps an eye on the release");
  expect(screen.saveEnabled).toBe(false);
  // Shown beside Save and said with it, hints on or off; the visible line is skipped so it is said once.
  expect(screen.saveValue).toBe("Scout's computer isn't connected.");
  expect(screen.shown("Scout's computer isn't connected.")).toEqual([{ hiddenFromReader: true }]);
  await screen.reconnect();
  expect(screen.purpose).toBe("Keeps an eye on the release");
  expect(screen.saveEnabled).toBe(true);
  expect(screen.saveValue).toBe(null);
  expect(screen.shown("Scout's computer isn't connected.")).toEqual([]);
});

it("once the computer refuses the bot list, the row shows no name and does not open, and an open sheet closes for good", async () => {
  await using screen = await settings();
  await screen.answer(AsyncResult.success(botList));
  await screen.openRow();
  expect(screen.sheetOpen).toBe(true);
  await screen.answer(
    AsyncResult.failure(Cause.fail(refused), {
      previousSuccess: Option.some(AsyncResult.success(botList)),
    }),
  );
  expect(screen.row).toBe("GOAT Bot, Couldn't load");
  expect(screen.sheetOpen).toBe(false);
  await screen.openRow();
  expect(screen.sheetOpen).toBe(false);
  // Allowed again: the name returns, and the sheet stays closed until the person opens it.
  await screen.answer(AsyncResult.success(botList));
  expect(screen.row).toBe("🐐 Scout, Edit");
  expect(screen.sheetOpen).toBe(false);
});

it("after a refusal the row reads Loading with no name while the list is read again, and Couldn't load while the refusal stands", async () => {
  await using screen = await settings();
  await screen.answer(AsyncResult.success(botList));
  const refusal = AsyncResult.failure(Cause.fail(refused), {
    previousSuccess: Option.some(AsyncResult.success(botList)),
  });
  await screen.answer(refusal);
  expect(screen.row).toBe("GOAT Bot, Couldn't load");
  // Access back: the list is asked again and has not answered.
  await screen.answer(AsyncResult.waitingFrom(Option.some(refusal)));
  expect(screen.row).toBe("GOAT Bot, Loading…");
  await screen.openRow();
  expect(screen.sheetOpen).toBe(false);
  // Refused again, the refusal stands.
  await screen.answer(refusal);
  expect(screen.row).toBe("GOAT Bot, Couldn't load");
  await screen.answer(AsyncResult.initial(true));
  expect(screen.row).toBe("GOAT Bot, Loading…");
  await screen.answer(AsyncResult.success(botList));
  expect(screen.row).toBe("🐐 Scout, Edit");
});

it("without permission the row says so, and offline it says Offline first", async () => {
  await using screen = await settings();
  await screen.answer(AsyncResult.success(botList));
  await screen.deny();
  expect(screen.row).toBe("🐐 Scout, Permission required");
  await screen.drop();
  expect(screen.row).toBe("🐐 Scout, Offline");
});

it("a list read again from nothing after a long drop reads Loading, not Not started yet", async () => {
  await using screen = await settings();
  expect(screen.row).toBe("GOAT Bot, Loading…");
  await screen.answer(AsyncResult.success(botList));
  await screen.drop();
  await screen.forgetRead();
  await screen.reconnect();
  expect(screen.row).toBe("GOAT Bot, Loading…");
  await screen.answer(AsyncResult.success(botList));
  expect(screen.row).toBe("🐐 Scout, Edit");
});

it("once the connection is refused the row reads Couldn't load, not Offline or Loading", async () => {
  await using screen = await settings();
  await screen.answer(AsyncResult.success(botList));
  await screen.refuseConnection();
  expect(screen.row).toBe("GOAT Bot, Couldn't load");
});

it("offline, Messages, Workers and Model keep their last values with every control off and the reason read first, an open picker closes, and reconnecting turns them back on (#3503)", async () => {
  const offline = "Last read from Studio, so these may be out of date. Changes need it connected.";
  await using screen = await settings(config);
  await screen.openModel();
  expect(screen.choices).toEqual(["Fast"]);
  expect(screen.modelRowIcon).toBe("cube");
  await screen.drop();
  expect(screen.toggle("Answer with the bot session")).toEqual({ checked: true, disabled: true });
  expect(screen.toggle("Automatically choose a worker computer")).toEqual({
    checked: true,
    disabled: true,
  });
  expect(screen.modelRow).toEqual({ label: "GOAT Bot model, Automatic", disabled: true });
  expect(screen.choices).toEqual([]);
  expect(screen.shown(offline)).toHaveLength(1);
  expect(screen.readsBefore(offline, "Messages")).toBe(true);
  await screen.reconnect();
  expect(screen.toggle("Answer with the bot session")).toEqual({ checked: true, disabled: false });
  expect(screen.toggle("Automatically choose a worker computer")).toEqual({
    checked: true,
    disabled: false,
  });
  expect(screen.modelRow).toEqual({ label: "GOAT Bot model, Automatic", disabled: false });
  expect(screen.choices).toEqual([]);
  expect(screen.shown(offline)).toEqual([]);
});

it("once the connection is refused, Messages, Workers and Model show none of that computer's settings and say they couldn't load (#3503)", async () => {
  await using screen = await settings(config);
  expect(screen.toggle("Answer with the bot session")).not.toBe(null);
  await screen.refuseConnection();
  expect(screen.toggle("Answer with the bot session")).toBe(null);
  expect(screen.toggle("Automatically choose a worker computer")).toBe(null);
  expect(screen.modelRow).toBe(null);
  expect(screen.titles).toEqual(["Profile", "Computers", "Messages", "Workers", "Model", "Visibility"]);
  expect(screen.shown("Couldn't load these settings from Studio.")).toHaveLength(1);
});

it("offline with no config ever loaded, Messages, Workers and Model keep their titles and say they show when the computer connects (#3503)", async () => {
  await using screen = await settings(null);
  await screen.drop();
  expect(screen.titles).toEqual(["Profile", "Computers", "Messages", "Workers", "Model", "Visibility"]);
  expect(screen.shown("Shown when Studio connects.")).toHaveLength(1);
});

it("connected, a bot-list refusal hides Messages, Workers and Model and closes an open picker; asked again they read Loading, or wait for the computer offline, and return once the list answers (#3503)", async () => {
  await using screen = await settings(config);
  await screen.answer(AsyncResult.success(botList));
  await screen.openModel();
  expect(screen.choices).toEqual(["Fast"]);
  expect(screen.modelRowIcon).toBe("cube");
  const refusal = AsyncResult.failure(Cause.fail(refused), {
    previousSuccess: Option.some(AsyncResult.success(botList)),
  });
  await screen.answer(refusal);
  expect(screen.toggle("Answer with the bot session")).toBe(null);
  expect(screen.toggle("Automatically choose a worker computer")).toBe(null);
  expect(screen.modelRow).toBe(null);
  expect(screen.choices).toEqual([]);
  expect(screen.titles).toEqual(["Profile", "Computers", "Messages", "Workers", "Model", "Visibility"]);
  expect(screen.shown("Couldn't load these settings from Studio.")).toHaveLength(1);
  // Access back: the list is asked again and has not answered.
  await screen.answer(AsyncResult.waitingFrom(Option.some(refusal)));
  expect(screen.toggle("Answer with the bot session")).toBe(null);
  expect(screen.shown("Couldn't load these settings from Studio.")).toEqual([]);
  expect(screen.shown("Loading…")).toHaveLength(1);
  // The fresh list fails for another reason: that is a failure to load, as Profile says.
  await screen.answer(AsyncResult.failure(Cause.fail({ _tag: "RequestTimeout" })));
  expect(screen.shown("Couldn't load these settings from Studio.")).toHaveLength(1);
  await screen.drop();
  expect(screen.shown("Shown when Studio connects.")).toHaveLength(1);
  expect(screen.shown("Couldn't load these settings from Studio.")).toEqual([]);
  await screen.reconnect();
  await screen.answer(AsyncResult.success(botList));
  expect(screen.toggle("Answer with the bot session")).toEqual({ checked: true, disabled: false });
  expect(screen.modelRow).toEqual({ label: "GOAT Bot model, Automatic", disabled: false });
  expect(screen.shown("Loading…")).toEqual([]);
});

it("a switch or model choice pressed after a bot-list refusal or a drop reaches the store, before the screen renders it, saves nothing (#3503)", async () => {
  await using screen = await settings(config);
  await screen.answer(AsyncResult.success(botList));
  await screen.openModel();
  screen.answerNow(
    AsyncResult.failure(Cause.fail(refused), {
      previousSuccess: Option.some(AsyncResult.success(botList)),
    }),
  );
  await screen.flip("Answer with the bot session");
  expect(screen.saves).toBe(0);
  await screen.answer(AsyncResult.success(botList));
  await screen.openModel();
  screen.dropNow();
  await screen.choose("Fast");
  expect(screen.saves).toBe(0);
});

it("offers Archive for active member bots (never main) and folds archived ones under Archived (N) with Restore and no delete, wired to deleteBot and restoreBot", async () => {
  const activeMember = {
    botId: "bot-ci",
    role: "member",
    name: "CI Watcher",
    avatar: null,
    purpose: "Checks pipelines",
    color: null,
    hidden: false,
    state: "active",
    defaultModelSelection: null,
  };
  const archivedMember = {
    botId: "bot-docs",
    role: "member",
    name: "Docs Helper",
    avatar: null,
    purpose: "Maintains docs",
    color: null,
    hidden: false,
    state: "deleted",
    defaultModelSelection: null,
  };

  await using screen = await settings(config);
  await screen.answer(AsyncResult.success({ bots: [main, activeMember, archivedMember] }));

  // Main bot is never offered Archive; member bots expose Archive / Restore rows.
  expect(screen.rowByLabel("🐐 Scout, Archive")).toBe(null);
  expect(screen.rowByLabel("CI Watcher, Archive")).toEqual({
    label: "CI Watcher, Archive",
    disabled: false,
    icon: "archivebox",
  });
  // Archived bots stay folded away until asked for.
  expect(screen.titles).toEqual([
    "Profile",
    "Session and memory",
    "Member bots",
    "Archived bots",
    "Computers",
    "Messages",
    "Workers",
    "Model",
    "Visibility",
  ]);
  expect(screen.rowByLabel("Docs Helper, Restore")).toBe(null);
  await screen.pressRowByLabel("Archived (1), Show");
  expect(screen.rowByLabel("Docs Helper, Restore")).toEqual({
    label: "Docs Helper, Restore",
    disabled: false,
    icon: "arrow.uturn.backward",
  });
  expect(screen.rowByLabel("Archived (1), Hide")).not.toBe(null);
  // The phone cannot delete a bot for good (the host keeps delete_bot to its own UI); it says where
  // that is done and offers no button for it.
  expect(
    screen.shown(
      "Archived bots keep their conversation until restored or permanently deleted. To delete a bot permanently, use GOAT on its host computer.",
    ),
  ).toHaveLength(1);
  expect(screen.rowLabels.filter((label) => /delete/i.test(label))).toEqual([]);

  // Archiving an active member asks for confirmation before dispatching deleteBot.
  await screen.pressRowByLabel("CI Watcher, Archive");
  expect(alertSpy).toHaveBeenCalledTimes(1);
  expect(commandCalls).toEqual([]);
  const buttons = alertSpy.mock.calls[0]?.[2] as Array<{ text: string; onPress?: () => void }>;
  const confirmArchive = buttons.find((button) => button.text === "Archive");
  expect(confirmArchive).toBeDefined();
  await act(async () => {
    confirmArchive?.onPress?.();
  });
  expect(commandCalls).toEqual([
    {
      command: channelEnvironment.deleteBot,
      args: { environmentId: "env", input: { botId: "bot-ci" } },
    },
  ]);

  // Restoring an archived member dispatches restoreBot directly.
  commandCalls.length = 0;
  await screen.pressRowByLabel("Docs Helper, Restore");
  expect(commandCalls).toEqual([
    {
      command: channelEnvironment.restoreBot,
      args: { environmentId: "env", input: { botId: "bot-docs" } },
    },
  ]);

  // Offline disables member lifecycle rows.
  await screen.drop();
  expect(screen.rowByLabel("CI Watcher, Offline")).toMatchObject({ disabled: true });
  expect(screen.rowByLabel("Docs Helper, Offline")).toMatchObject({ disabled: true });
  // Folding again hides the archived rows.
  await screen.pressRowByLabel("Archived (1), Hide");
  expect(screen.rowByLabel("Docs Helper, Offline")).toBe(null);
});

it("Memory isolation: one switch per bot that answers, saved through updateBot's excludeSharedMemory, off offline or without permission with the reason, and put back with the error when a save fails", async () => {
  const isolatedMember = {
    botId: "bot-ci",
    role: "member",
    name: "CI Watcher",
    avatar: null,
    purpose: "",
    color: null,
    state: "active",
    defaultModelSelection: null,
    excludeSharedMemory: true,
  };
  const archivedMember = { ...isolatedMember, botId: "bot-docs", name: "Docs Helper", state: "deleted" };
  const bots = { bots: [main, isolatedMember, archivedMember] };
  // An older server, without goatBotMemoryIsolation, shows no switch at all.
  {
    await using screen = await settings(config);
    await screen.answer(AsyncResult.success(bots));
    expect(screen.titles).not.toContain("Memory");
    expect(screen.toggle("Keep Scout's memory separate")).toBe(null);
  }
  await using screen = await settings(config);
  capabilities.goatBotMemoryIsolation = true;
  await screen.reconnect();
  await screen.answer(AsyncResult.success(bots));
  expect(screen.toggle("Keep Scout's memory separate")).toEqual({ checked: false, disabled: false });
  expect(screen.toggle("Keep CI Watcher's memory separate")).toEqual({ checked: true, disabled: false });
  // An archived bot answers nothing, so it has no switch.
  expect(screen.toggle("Keep Docs Helper's memory separate")).toBe(null);

  await screen.flip("Keep Scout's memory separate");
  expect(commandCalls).toEqual([
    {
      command: channelEnvironment.updateBot,
      args: { environmentId: "env", input: { botId: "main", excludeSharedMemory: true } },
    },
  ]);
  // Saved: the switch stays on before the bot list reports it.
  expect(screen.toggle("Keep Scout's memory separate")).toEqual({ checked: true, disabled: false });

  // A failed save puts the switch back and says why.
  commandCalls.length = 0;
  nextCommandResult.value = { _tag: "Failure", cause: Cause.fail(new Error("Bot not found.")) };
  await screen.flip("Keep CI Watcher's memory separate");
  expect(commandCalls).toHaveLength(1);
  expect(screen.toggle("Keep CI Watcher's memory separate")).toEqual({ checked: true, disabled: false });
  expect(screen.shown("Bot not found.")).toHaveLength(1);

  // Without permission, or offline, the switches keep their values, stay off and say why.
  await screen.deny();
  expect(screen.toggle("Keep CI Watcher's memory separate")).toEqual({ checked: true, disabled: true });
  expect(screen.shown("This device doesn't have permission to change bot memory.")).toHaveLength(1);
  await screen.drop();
  expect(screen.toggle("Keep CI Watcher's memory separate")).toEqual({ checked: true, disabled: true });
  expect(screen.shown("Changing memory needs the computer connected.")).toHaveLength(1);
  commandCalls.length = 0;
  await screen.flip("Keep Scout's memory separate");
  expect(commandCalls).toEqual([]);
});

it("Memory isolation: a saved switch follows the next bot list read, even one where another device put it back (S2f P2-b)", async () => {
  await using screen = await settings(config);
  capabilities.goatBotMemoryIsolation = true;
  await screen.reconnect();
  await screen.answer(AsyncResult.success(botList));
  await screen.flip("Keep Scout's memory separate");
  expect(screen.toggle("Keep Scout's memory separate")).toEqual({ checked: true, disabled: false });
  // The save's re-read is still on its way: the last answer is not the bot's word on the save.
  await screen.answer(AsyncResult.success(botList, { waiting: true }));
  expect(screen.toggle("Keep Scout's memory separate")).toEqual({ checked: true, disabled: false });
  // It arrives without the change, because another device turned it off again: the switch says so.
  await screen.answer(AsyncResult.success({ bots: [{ ...main, excludeSharedMemory: false }] }));
  expect(screen.toggle("Keep Scout's memory separate")).toEqual({ checked: false, disabled: false });

  // Saved again, a read that agrees keeps it on, and a later one that does not turns it off.
  await screen.flip("Keep Scout's memory separate");
  await screen.answer(AsyncResult.success({ bots: [{ ...main, excludeSharedMemory: true }] }));
  expect(screen.toggle("Keep Scout's memory separate")).toEqual({ checked: true, disabled: false });
  await screen.answer(AsyncResult.success({ bots: [{ ...main, excludeSharedMemory: false }] }));
  expect(screen.toggle("Keep Scout's memory separate")).toEqual({ checked: false, disabled: false });
});

it("Memory isolation: a bot list read that lands while the save is on its way does not flip the saved switch back (S2h P2)", async () => {
  await using screen = await settings(config);
  capabilities.goatBotMemoryIsolation = true;
  await screen.reconnect();
  await screen.answer(AsyncResult.success(botList));
  let finishSave!: () => void;
  nextCommandGate.value = new Promise<void>((resolve) => {
    finishSave = resolve;
  });
  await screen.flip("Keep Scout's memory separate");
  expect(commandCalls).toHaveLength(1);
  expect(screen.toggle("Keep Scout's memory separate")).toEqual({ checked: true, disabled: true });
  // A read asked before the save lands while it is still on its way, still without the change.
  await screen.answer(AsyncResult.success({ bots: [{ ...main, excludeSharedMemory: false }] }));
  await act(async () => finishSave());
  // Saved: that older read is not the bot's word on the save, so the switch stays on.
  expect(screen.toggle("Keep Scout's memory separate")).toEqual({ checked: true, disabled: false });
  // The next read decides, as before.
  await screen.answer(AsyncResult.success({ bots: [{ ...main, excludeSharedMemory: true }] }));
  expect(screen.toggle("Keep Scout's memory separate")).toEqual({ checked: true, disabled: false });
  await screen.answer(AsyncResult.success({ bots: [{ ...main, excludeSharedMemory: false }] }));
  expect(screen.toggle("Keep Scout's memory separate")).toEqual({ checked: false, disabled: false });
});

it("Visibility: Show GOAT Bot threads is off by default and is the same device-local preference Thread behavior switches", async () => {
  await using screen = await settings(config);
  await screen.answer(AsyncResult.success(botList));
  const shown = () => {
    const preferences = appAtomRegistry.get(mobilePreferencesAtom);
    return AsyncResult.isSuccess(preferences) ? preferences.value.showGoatBotThreads : "unloaded";
  };
  expect(screen.titles.at(-1)).toBe("Visibility");
  expect(screen.toggle("Show GOAT Bot threads")).toEqual({ checked: false, disabled: false });

  // On here: the one preference the thread list and Thread behavior read, saved on this phone.
  await screen.flip("Show GOAT Bot threads");
  expect(shown()).toBe(true);
  expect(storedPreferences.value.showGoatBotThreads).toBe(true);
  expect(screen.toggle("Show GOAT Bot threads")).toEqual({ checked: true, disabled: false });

  // Off from Thread behavior, which writes through the same setter: this switch follows.
  await act(async () => appAtomRegistry.set(updateMobilePreferencesAtom, { showGoatBotThreads: false }));
  expect(screen.toggle("Show GOAT Bot threads")).toEqual({ checked: false, disabled: false });
  expect(storedPreferences.value.showGoatBotThreads).toBe(false);
});

it("before any machine is paired, the page asks to pair one instead of updating a server", async () => {
  homeOverride.value = { supported: false, environments: [], targets: [] };
  try {
    await using screen = await settings();
    expect(screen.text).toContain("Pair a machine to choose where GOAT Bot runs.");
    expect(screen.text).not.toMatch(/server/i);
  } finally {
    homeOverride.value = null;
  }
});

it("a paired computer too old for GOAT Bot homes asks to update GOAT on it", async () => {
  homeOverride.value = { supported: false };
  try {
    await using screen = await settings();
    expect(screen.text).toContain("Update GOAT on your computer to choose where GOAT Bot runs.");
    expect(screen.text).not.toMatch(/server/i);
  } finally {
    homeOverride.value = null;
  }
});
