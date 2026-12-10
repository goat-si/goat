// @vitest-environment jsdom
// A Bot Home task row reads whether its own machine is connected; another computer connecting or dropping must not
// render every row again (each row may render a markdown summary).
import { RegistryContext, useAtomValue } from "@effect/atom-react";
import type { GoatBotTaskCard } from "@goat/client-runtime/goatBot";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

const atoms = vi.hoisted(() => ({
  registry: null as unknown,
  environments: null as unknown,
  hotShell: null as unknown,
  ready: null as unknown,
  connection: null as unknown,
  renders: new Map<string, number>(),
}));

vi.mock("react-native", () => ({
  View: (props: { children?: ReactNode }) => <div>{props.children}</div>,
  Text: (props: { children?: ReactNode }) => <span>{props.children}</span>,
  Pressable: (props: { children?: ReactNode; accessibilityLabel?: string }) => (
    <button aria-label={props.accessibilityLabel}>{props.children}</button>
  ),
}));
vi.mock("../settings/appearance/useScaledTextRole", () => ({ useScaledTextRole: () => ({}) }));
vi.mock("./GoatBotMarkdown", () => ({ GoatBotMarkdown: () => null }));
// Counts the row's renders: each render of a row draws its plain summary exactly once.
vi.mock("./GoatBotLinkedText", () => ({
  GoatBotLinkedText: (props: { readonly text: string }) => {
    atoms.renders.set(props.text, (atoms.renders.get(props.text) ?? 0) + 1);
    return null;
  },
}));
// The registry module's own reads, over writable atoms: what the live workspace projection would emit.
vi.mock("../../state/workspace", async () => {
  const { Atom, AtomRegistry } = await import("effect/reactivity");
  atoms.registry = AtomRegistry.make();
  atoms.environments = Atom.make<ReadonlyArray<{ environmentId: string; connectionState: string }>>([]).pipe(Atom.keepAlive);
  atoms.ready = Atom.make(true).pipe(Atom.keepAlive);
  atoms.connection = Atom.make({ connectionState: "ready", connectionError: null }).pipe(Atom.keepAlive);
  const environmentsAtom = atoms.environments as Atom.Atom<ReadonlyArray<{ environmentId: string; connectionState: string }>>;
  return {
    workspaceConnections: { environmentsAtom },
    useConnectionsReady: () => useAtomValue(atoms.ready as Atom.Atom<boolean>),
    useWorkspaceEnvironments: () => useAtomValue(environmentsAtom),
    useWorkspaceConnectionState: () => useAtomValue(atoms.connection as Atom.Atom<{ connectionState: string; connectionError: null }>),
  };
});
vi.mock("../../state/shell", async () => {
  const { Atom } = await import("effect/reactivity");
  atoms.hotShell = Atom.make<ReadonlyArray<unknown>>([]).pipe(Atom.keepAlive);
  return { hotShellEnvironmentsAtom: atoms.hotShell };
});
vi.mock("../../components/ui/Dialog", () => ({ alert: vi.fn() }));
vi.mock("@goat/shared/goatConnect", () => ({ isGoatConnectEnabled: () => false }));
vi.mock("../cloud/publicConfig", () => ({ hasCloudPublicConfig: () => false }));
vi.mock("../connection/useConnectionController", () => ({ useConnectionController: () => ({}) }));
vi.mock("../../state/atom-registry", () => ({ appAtomRegistry: { get: () => null, set: vi.fn() } }));
vi.mock("../../connection/catalog", () => ({ environmentCatalog: { catalogValueAtom: {} } }));
vi.mock("../../state/presentation", () => ({ environmentPresentations: { presentationAtom: {} } }));
vi.mock("../../state/session", () => ({ environmentSession: { preparedConnectionValueAtom: {} } }));
vi.mock("../../state/server", () => ({ serverEnvironment: { configValueAtom: {} } }));
vi.mock("../../state/remote-environment-projections", () => ({
  createRemoteEnvironmentProjectionAtoms: () => ({ runtimeStateAtom: () => ({}), savedConnectionAtom: () => ({}) }),
}));

import { Atom, type AtomRegistry } from "effect/reactivity";
import { GoatBotTaskRow } from "./GoatBotTaskRow";

const remoteCard = (id: string, environmentId: string, host: string) =>
  ({
    key: id,
    revision: 1,
    updatedAt: "2026-11-11T02:00:00.000Z",
    title: "Task " + id,
    statusLabel: "Working",
    tone: "active",
    sourceLabel: null,
    summary: "summary " + id,
    attentionLabel: null,
    pullRequests: [],
    target: { kind: "thread", environmentId, threadId: "thread-" + id, host },
  }) as unknown as GoatBotTaskCard;

it("renders a row again only when its own machine's connection changes", async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const registry = atoms.registry as AtomRegistry.AtomRegistry;
  const environments = atoms.environments as Atom.Writable<ReadonlyArray<{ environmentId: string; connectionState: string }>>;
  const set = (studio: string, laptop: string) =>
    act(() =>
      registry.set(environments, [
        { environmentId: "studio", connectionState: studio },
        { environmentId: "laptop", connectionState: laptop },
      ]),
    );
  await set("connected", "connected");
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(async () =>
    root.render(
      <RegistryContext.Provider value={registry}>
        <GoatBotTaskRow card={remoteCard("a", "studio", "studio")} onSelectThread={vi.fn()} />
        <GoatBotTaskRow card={remoteCard("b", "studio", "studio")} onSelectThread={vi.fn()} />
        <GoatBotTaskRow card={remoteCard("c", "laptop", "laptop")} onSelectThread={vi.fn()} />
      </RegistryContext.Provider>,
    ),
  );
  const counts = () => ["a", "b", "c"].map((id) => atoms.renders.get("summary " + id) ?? 0);
  expect(counts()).toEqual([1, 1, 1]);
  expect(container.textContent).not.toContain("Connect");

  // The laptop drops: only its row changes ("Connect laptop to open"); the studio rows stay as they were.
  await set("connected", "connecting");
  expect(counts()).toEqual([1, 1, 2]);
  expect(container.textContent).toContain("Connect laptop to open");

  // A third computer appears and the laptop stays down: nothing any row shows changes.
  await act(() =>
    registry.set(environments, [
      { environmentId: "studio", connectionState: "connected" },
      { environmentId: "laptop", connectionState: "connecting" },
      { environmentId: "mini", connectionState: "connected" },
    ]),
  );
  expect(counts()).toEqual([1, 1, 2]);
  await act(async () => root.unmount());
});
