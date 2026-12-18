// #5921: Settings > Memory > Configure on a paired phone changes the host's memory and Dreaming settings and its
// Dreaming provider consent through the GOAT 2 session, and shows explicit read-only rows when it cannot.
import { act, type ReactNode } from "react";
import { afterEach, expect, it, vi } from "vite-plus/test";

// The Memory settings menu row draws a native chevron; SF Symbols / Tabler glyphs draw nothing here.
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("./components/SettingsMotion", () => ({
  SettingsSectionEntrance: ({ children }: { readonly children?: ReactNode }) => <>{children}</>,
  SettingsDisclosure: (props: {
    readonly label?: string;
    readonly collapsedLabel?: string;
    readonly expandedLabel?: string;
    readonly expanded: boolean;
    readonly onToggle: () => void;
    readonly children?: ReactNode;
  }) => (
    <div>
      <button type="button" onClick={props.onToggle}>
        {props.expanded ? (props.expandedLabel ?? props.label) : (props.collapsedLabel ?? props.label)}
      </button>
      {props.expanded ? props.children : null}
    </div>
  ),
}));
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as PubSub from "effect/PubSub";
import * as Stream from "effect/Stream";
import { GOAT2_MEMORY_SETTINGS_METHODS, type Goat2MemorySettingsState } from "@goat2/client-runtime/goat2/memory";
import { createNativeMemoryHarness, nativeEnv, renderNative } from "../../testing/memoryNativeHarness";

let view: ReturnType<typeof renderNative> | undefined;
let harness: ReturnType<typeof createNativeMemoryHarness> | undefined;
afterEach(async () => {
  await view?.unmount(); view = undefined;
  harness?.dispose(); harness = undefined;
  vi.restoreAllMocks();
});

const baseSettings = {
  memoryEnabled: true,
  episodicRetention: "90d" as const,
  dreamEnabled: true,
  dreamRequireL1Approval: true,
  dreamAuthorizedProviders: ["codex"],
};

// Polls (bounded by vi.waitFor) until the screen shows the expectation; each poll lets React apply pending updates.
async function settle(shown: () => void) {
  await vi.waitFor(async () => {
    await act(async () => {});
    shown();
  });
}

async function setup(
  initial: Goat2MemorySettingsState,
  update = vi.fn((_patch: unknown) => Effect.void),
  subscribe?: () => Stream.Stream<Goat2MemorySettingsState, Error>,
  dreamProviders?: () => Effect.Effect<readonly { instanceId: string; name: string; canAuthorize: boolean }[]>,
) {
  const h = harness = createNativeMemoryHarness();
  vi.doUnmock("./MemoryV2Screen");
  vi.doMock("../../components/ui/SegmentedControl", () => ({
    SegmentedControl: (props: { options: readonly { value: string; label: string }[]; onSelect: (value: string) => void }) => (
      <div>{props.options.map((option) => <button key={option.value} onClick={() => props.onSelect(option.value)}>{option.label}</button>)}</div>
    ),
  }));
  vi.doMock("../../components/ui/AppText", async () => ({
    AppText: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
    AppTextInput: () => <input />,
  }));
  const { buildDefaultMemoryV2Snapshot } = await import("./MemoryV2Screen");
  const snapshot = { ...buildDefaultMemoryV2Snapshot("Test hub", true), deviceId: "device-a" };
  vi.doMock("./Goat2Memory", async (importOriginal) => ({
    ...(await importOriginal<typeof import("./Goat2Memory")>()),
    watchGoat2MemorySnapshots: () => Stream.concat(Stream.succeed(snapshot), Stream.never),
  }));
  const feed = Effect.runSync(PubSub.unbounded<Goat2MemorySettingsState>());
  const client = {
    [GOAT2_MEMORY_SETTINGS_METHODS.subscribe]: subscribe ?? (() => Stream.concat(Stream.succeed(initial), Stream.fromPubSub(feed))),
    [GOAT2_MEMORY_SETTINGS_METHODS.update]: update,
    [GOAT2_MEMORY_SETTINGS_METHODS.dreamProviders]: dreamProviders ?? (() => Effect.succeed([
      { instanceId: "codex", name: "Codex", canAuthorize: true },
      { instanceId: "claudeAgent", name: "Claude", canAuthorize: true },
      { instanceId: "cursor", name: "Cursor", canAuthorize: false },
    ])),
  };
  const { SettingsMemoryRouteScreen } = await import("./SettingsMemoryRouteScreen");
  // Set right before the render mounts them: an unmounted atom value can be dropped while an import is awaited.
  h.registry.set(h.transport(nativeEnv), Option.some({ client } as never));
  h.registry.set(h.prepared(nativeEnv), Option.some({ target: { _tag: "Goat2PenConnectionTarget" } } as never));
  const rendered = view = renderNative(h, <SettingsMemoryRouteScreen route={{ params: { environmentId: nativeEnv } }} />);
  await rendered.render();
  // Bounded waits on what the screen shows: the memory snapshot, then the settings feed.
  await settle(() => expect(anyButton(rendered.container, "Configure")).toBeDefined());
  await rendered.click("Configure");
  await settle(() => expect(rendered.container.textContent).not.toContain("Loading memory settings"));
  const publish = async (state: Goat2MemorySettingsState, shown: () => void) => {
    await act(async () => { Effect.runSync(PubSub.publish(feed, state)); });
    await settle(shown);
  };
  return { view: rendered, update, publish };
}

function control(container: HTMLElement, label: string) {
  return [...container.querySelectorAll<HTMLButtonElement>("[role=switch]")].find((node) => node.textContent === label);
}
function anyButton(container: HTMLElement, label: string) {
  return [...container.querySelectorAll("button")].find(
    (node) => node.textContent?.startsWith(label) || node.getAttribute("aria-label")?.startsWith(label),
  );
}

const MEMORY = "Use GOAT memory in conversations";
const L1 = "Require approval before Dreaming edits MEMORY.md";
const DREAM = "Automatic dreaming";

it("wires memory, retention, L1 approval and automatic Dreaming to the host settings update", async () => {
  const { view, update } = await setup({ state: "writable", settings: baseSettings });
  for (const label of [MEMORY, L1, DREAM]) expect(control(view.container, label), label).toBeDefined();

  await act(async () => { control(view.container, DREAM)!.click(); });
  expect(update).toHaveBeenLastCalledWith({ memoryDreamEnabled: false });
  expect(control(view.container, DREAM)!.getAttribute("aria-checked")).toBe("false");

  await act(async () => { control(view.container, MEMORY)!.click(); });
  expect(update).toHaveBeenLastCalledWith({ memoryEnabled: false });
  await act(async () => { control(view.container, L1)!.click(); });
  expect(update).toHaveBeenLastCalledWith({ memoryDreamRequireL1Approval: false });
  // Retention is a menu row (PHIL-05): its choices appear only after the row opens the menu.
  expect(anyButton(view.container, "30 days")).toBeUndefined();
  await view.click("Keep daily notes, 90 days");
  await view.click("30 days");
  expect(update).toHaveBeenLastCalledWith({ memoryEpisodicRetention: "30d" });
  expect(update).toHaveBeenCalledTimes(4);
});

it("revokes and grants Dreaming provider consent and follows what the host saved", async () => {
  const { view, update, publish } = await setup({ state: "writable", settings: baseSettings });
  expect(control(view.container, "Codex")!.getAttribute("aria-checked")).toBe("true");
  expect(control(view.container, "Claude")!.getAttribute("aria-checked")).toBe("false");
  // Not ready and never granted: shown nowhere, so it cannot be granted by mistake.
  expect(control(view.container, "Cursor")).toBeUndefined();

  await act(async () => { control(view.container, "Codex")!.click(); });
  expect(update).toHaveBeenLastCalledWith({ memoryDreamAuthorizedProviders: [] });
  await publish(
    { state: "writable", settings: { ...baseSettings, dreamAuthorizedProviders: [] } },
    () => expect(control(view.container, "Codex")!.getAttribute("aria-checked")).toBe("false"),
  );

  await act(async () => { control(view.container, "Claude")!.click(); });
  expect(update).toHaveBeenLastCalledWith({ memoryDreamAuthorizedProviders: ["claudeAgent"] });
});

it("keeps a grant for a removed provider revocable", async () => {
  const { view, update } = await setup({
    state: "writable",
    settings: { ...baseSettings, dreamAuthorizedProviders: ["codex", "old-provider"] },
  });
  await act(async () => { control(view.container, "old-provider")!.click(); });
  expect(update).toHaveBeenLastCalledWith({ memoryDreamAuthorizedProviders: ["codex"] });
});

it("shows a refused change and springs the switch back", async () => {
  const update = vi.fn((_patch: unknown) => Effect.fail(new Error("This computer refused the change.")));
  const { view } = await setup({ state: "writable", settings: baseSettings }, update as never);
  await act(async () => { control(view.container, DREAM)!.click(); });
  expect(update).toHaveBeenCalledTimes(1);
  expect(view.container.textContent).toContain("This computer refused the change.");
  expect(control(view.container, DREAM)!.getAttribute("aria-checked")).toBe("true");
});

it("waits for one save before taking another change", async () => {
  let finish!: () => void;
  const update = vi.fn((_patch: unknown) => Effect.promise(() => new Promise<void>((resolve) => { finish = resolve; })));
  const { view } = await setup({ state: "writable", settings: baseSettings }, update);
  await act(async () => { control(view.container, DREAM)!.click(); });
  expect(control(view.container, MEMORY)!.disabled).toBe(true);
  expect(control(view.container, "Codex")!.disabled).toBe(true);
  await act(async () => { control(view.container, MEMORY)!.click(); });
  expect(update).toHaveBeenCalledTimes(1);
  await act(async () => { finish(); });
  expect(control(view.container, MEMORY)!.disabled).toBe(false);
});

it.each([
  ["outdated" as const, "Update GOAT on Test hub to change these settings from your phone."],
  ["no_permission" as const, "This phone is not allowed to change settings on Test hub."],
])("shows read-only rows without a tap target when the host is %s", async (state, reason) => {
  const { view, update } = await setup({ state, settings: baseSettings });
  expect(view.container.textContent).toContain(reason);
  for (const label of [MEMORY, L1, DREAM, "Codex"]) {
    expect(control(view.container, label), label).toBeUndefined();
    expect(anyButton(view.container, label), label).toBeUndefined();
  }
  expect(view.container.textContent).toContain("Automatic dreaming");
  expect(view.container.textContent).toContain("Allowed");
  expect(anyButton(view.container, "30 days")).toBeUndefined();
  // Read-only hosts show the retention value without a menu trigger.
  expect(view.container.textContent).toContain("Keep daily notes 90 days");
  expect(anyButton(view.container, "Keep daily notes")).toBeUndefined();
  expect(update).not.toHaveBeenCalled();
});


it("shows a change made on another device after this phone saved", async () => {
  const { view, update, publish } = await setup({ state: "writable", settings: baseSettings });
  await act(async () => { control(view.container, DREAM)!.click(); });
  expect(update).toHaveBeenLastCalledWith({ memoryDreamEnabled: false });
  await publish({ state: "writable", settings: { ...baseSettings, dreamEnabled: false } }, () =>
    expect(control(view.container, DREAM)!.getAttribute("aria-checked")).toBe("false"));
  // The desktop turns automatic Dreaming back on.
  await publish({ state: "writable", settings: { ...baseSettings, dreamEnabled: true } }, () =>
    expect(control(view.container, DREAM)!.getAttribute("aria-checked")).toBe("true"));
});

it("says the settings could not be loaded when the feed ends without an answer", async () => {
  const { view, update } = await setup({ state: "writable", settings: baseSettings }, undefined, () => Stream.empty);
  expect(view.container.textContent).toContain("Memory settings could not be loaded from Test hub.");
  expect(control(view.container, DREAM)).toBeUndefined();
  expect(anyButton(view.container, DREAM)).toBeUndefined();
  expect(update).not.toHaveBeenCalled();
});

it("goes read-only when the settings feed fails after its first answer", async () => {
  const { view, update } = await setup(
    { state: "writable", settings: baseSettings },
    undefined,
    () => Stream.concat(Stream.succeed<Goat2MemorySettingsState>({ state: "writable", settings: baseSettings }), Stream.fail(new Error("feed closed"))),
  );
  expect(view.container.textContent).toContain("Memory settings could not be loaded from Test hub.");
  for (const label of [MEMORY, DREAM, "Codex"]) expect(control(view.container, label), label).toBeUndefined();
  expect(update).not.toHaveBeenCalled();
});

it("keeps a grant made on another device when the phone revokes a different provider", async () => {
  const { view, update, publish } = await setup({ state: "writable", settings: baseSettings });
  // The desktop grants Claude while the phone shows Codex granted.
  await publish({ state: "writable", settings: { ...baseSettings, dreamAuthorizedProviders: ["codex", "claudeAgent"] } }, () =>
    expect(control(view.container, "Claude")!.getAttribute("aria-checked")).toBe("true"));
  await act(async () => { control(view.container, "Codex")!.click(); });
  expect(update).toHaveBeenLastCalledWith({ memoryDreamAuthorizedProviders: ["claudeAgent"] });
});

it("does not claim there are no providers while the provider list is loading", async () => {
  const { view } = await setup(
    { state: "writable", settings: { ...baseSettings, dreamAuthorizedProviders: [] } },
    undefined,
    undefined,
    () => Effect.never,
  );
  expect(view.container.querySelector('section[aria-label="Provider access"]')).not.toBeNull();
  expect(view.container.textContent).not.toContain("Sign in to a ready provider to authorize it.");
});
