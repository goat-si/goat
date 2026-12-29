// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { HostSettings, MachineRef, ServerProviderEntry } from "@goat2/contracts-rs";
import { HostProvider } from "../../host/HostProvider.tsx";
import type { HostClient } from "../../host/client.ts";
import { writePersistedLastUsedModel } from "../../surfaces.ts";
import { useThreadModelSelection } from "./useThreadSelectionModes.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const REMOTE_STUDIO: MachineRef = { nodeId: "node-studio", name: "Mac Studio" };

function providerEntry(over: Partial<ServerProviderEntry> & { instanceId: string; driver?: string; models?: string[] }): ServerProviderEntry {
  const driver = over.driver ?? over.instanceId;
  const models = over.models ?? ["gpt-6.1-sol"];
  return {
    instanceId: over.instanceId,
    driver,
    enabled: over.enabled ?? true,
    probe: {
      status: "ready",
      installed: true,
      auth: { status: "authenticated" },
      models: models.map((slug) => ({ slug, name: slug })),
      ...(over.probe ?? {}),
    },
    accountHealth: over.accountHealth,
    usage: over.usage,
  } as unknown as ServerProviderEntry;
}

function makeFakeClient(remoteSettings: Partial<HostSettings> = {}): HostClient {
  return {
    getSnapshot: () => ({ connection: "open", state: { cards: {}, providers: [], projects: [], bots: {} } }),
    subscribe: () => () => {},
    setDocumentHidden: () => {},
    multiAccountSettings: () => true,
    watchHostStatus: (cb: (status: unknown) => void) => {
      cb({ multiAccountSettings: true });
      return () => {};
    },
    watchSettings: (cb: (settings: HostSettings | null) => void) => {
      cb({ providerOrder: [], driverDefaultAccounts: {}, providerAccountOrder: {}, pausedAccounts: {} } as unknown as HostSettings);
      return () => {};
    },
    watchMachineSettings: (_machine: MachineRef, cb: (state: { status: "live"; settings: HostSettings }) => void) => {
      cb({
        status: "live",
        settings: {
          providerOrder: [],
          driverDefaultAccounts: {},
          providerAccountOrder: {},
          pausedAccounts: {},
          ...remoteSettings,
        } as unknown as HostSettings,
      });
      return () => {};
    },
  } as unknown as HostClient;
}

let container: HTMLDivElement;
let root: ReturnType<typeof createRoot>;

beforeEach(() => {
  localStorage.clear();
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  localStorage.clear();
  vi.restoreAllMocks();
});

describe("useThreadModelSelection remote fallback & remote accounts (#4)", () => {
  it("falls back to the remote machine's healthy provider instead of null when local/saved defaults are absent on the remote catalog", () => {
    writePersistedLastUsedModel({ instanceId: "claude-local-only", model: "claude-sonnet" });
    const remoteEntries = [
      providerEntry({ instanceId: "codex", driver: "codex", models: ["gpt-6.1-sol"] }),
    ];
    const client = makeFakeClient();
    let seen: ReturnType<typeof useThreadModelSelection> | undefined;

    function Probe({ entries }: { readonly entries: ServerProviderEntry[] | null }) {
      seen = useThreadModelSelection({
        card: null,
        newTarget: {
          machine: REMOTE_STUDIO,
          selectionMachineKey: REMOTE_STUDIO.nodeId,
          projectId: null,
          cwd: null,
          modelSelection: null,
          modelKey: "",
          workspaceStrategy: undefined,
          additionalWorkspaceRoots: [],
          namedWorkspace: null,
        } as unknown as Parameters<typeof useThreadModelSelection>[0]["newTarget"],
        providerEntries: entries,
      });
      return null;
    }

    // While remote catalog is still loading (null), must stay null (never leak local model).
    act(() => {
      root.render(
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
          <Probe entries={null} />
        </HostProvider>,
      );
    });
    expect(seen?.newSelection).toBeNull();

    // Once remote catalog arrives, must pick the remote machine's healthy provider instead of null.
    act(() => {
      root.render(
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
          <Probe entries={remoteEntries} />
        </HostProvider>,
      );
    });
    expect(seen?.newSelection).toEqual({ instanceId: "codex", model: "gpt-6.1-sol" });
  });

  it("respects the remote machine's default and paused accounts instead of reading local account prefs", () => {
    writePersistedLastUsedModel({ instanceId: "codex", model: "gpt-6.1-sol" });
    const remoteEntries = [
      providerEntry({ instanceId: "codex", driver: "codex", models: ["gpt-6.1-sol"] }),
      providerEntry({ instanceId: "codex-work", driver: "codex", models: ["gpt-6.1-sol"] }),
    ];
    // On Mac Studio, built-in `codex` is paused and `codex-work` is the default account.
    const client = makeFakeClient({
      driverDefaultAccounts: { codex: "codex-work" },
      pausedAccounts: { codex: ["codex"] },
    });
    let seen: ReturnType<typeof useThreadModelSelection> | undefined;

    function Probe() {
      seen = useThreadModelSelection({
        card: null,
        newTarget: {
          machine: REMOTE_STUDIO,
          selectionMachineKey: REMOTE_STUDIO.nodeId,
          projectId: null,
          cwd: null,
          modelSelection: null,
          modelKey: "",
          workspaceStrategy: undefined,
          additionalWorkspaceRoots: [],
          namedWorkspace: null,
        } as unknown as Parameters<typeof useThreadModelSelection>[0]["newTarget"],
        providerEntries: remoteEntries,
      });
      return null;
    }

    act(() => {
      root.render(
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
          <Probe />
        </HostProvider>,
      );
    });
    expect(seen?.newSelection).toEqual({ instanceId: "codex-work", model: "gpt-6.1-sol" });
  });

  it("never resurrects a paused savedDefault or cross-machine picked selection on a remote machine (R1 P1/P2)", () => {
    const remoteEntries = [
      providerEntry({ instanceId: "codex", driver: "codex", models: ["gpt-6.1-sol"] }),
      providerEntry({ instanceId: "codex-work", driver: "codex", models: ["gpt-6.1-sol"] }),
    ];
    const client = makeFakeClient({
      driverDefaultAccounts: { codex: "codex-work" },
      pausedAccounts: { codex: ["codex"] },
    });
    let seen: ReturnType<typeof useThreadModelSelection> | undefined;

    function Probe({ machine, entries }: { readonly machine: MachineRef | null; readonly entries: ServerProviderEntry[] | null }) {
      seen = useThreadModelSelection({
        card: null,
        newTarget: {
          machine,
          selectionMachineKey: machine?.nodeId ?? "",
          projectId: null,
          cwd: null,
          modelSelection: null,
          modelKey: "",
          workspaceStrategy: undefined,
          additionalWorkspaceRoots: [],
          namedWorkspace: null,
        } as unknown as Parameters<typeof useThreadModelSelection>[0]["newTarget"],
        providerEntries: entries,
      });
      return null;
    }

    // Explicitly pick `codex` on Local, then switch to Mac Studio where `codex` is paused and `codex-work` is default.
    act(() => {
      root.render(
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
          <Probe machine={null} entries={remoteEntries} />
        </HostProvider>,
      );
    });
    act(() => {
      seen?.setNewSelection({ instanceId: "codex", model: "gpt-6.1-sol" });
    });
    act(() => {
      root.render(
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
          <Probe machine={REMOTE_STUDIO} entries={remoteEntries} />
        </HostProvider>,
      );
    });
    expect(seen?.newSelection).toEqual({ instanceId: "codex-work", model: "gpt-6.1-sol" });
  });

  it("returns null rather than resurrecting a paused savedDefault when no healthy fallback exists (R1 P1)", () => {
    const entries = [
      providerEntry({ instanceId: "codex", driver: "codex", models: ["gpt-6.1-sol"] }),
    ];
    const client = makeFakeClient({
      pausedAccounts: { codex: ["codex"] },
    });
    // Also set welcome default via watchSettings on local & remote to the paused account.
    let seen: ReturnType<typeof useThreadModelSelection> | undefined;
    function Probe() {
      seen = useThreadModelSelection({
        card: null,
        newTarget: {
          machine: REMOTE_STUDIO,
          selectionMachineKey: REMOTE_STUDIO.nodeId,
          projectId: null,
          cwd: null,
          modelSelection: null,
          modelKey: "",
          workspaceStrategy: undefined,
          additionalWorkspaceRoots: [],
          namedWorkspace: null,
        } as unknown as Parameters<typeof useThreadModelSelection>[0]["newTarget"],
        providerEntries: entries,
      });
      return null;
    }

    act(() => {
      root.render(
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
          <Probe />
        </HostProvider>,
      );
    });
    expect(seen?.newSelection).toBeNull();
  });
});
