// @vitest-environment jsdom
// discipline-allow: test-bloat-ratio covers remote fallback, remote default/paused accounts, and cross-machine selection guard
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
const EMPTY_SETTINGS = { providerOrder: [], driverDefaultAccounts: {}, providerAccountOrder: {}, pausedAccounts: {} };
const providerEntry = (instanceId: string, driver = instanceId, models = ["gpt-6.1-sol"]) =>
  ({ instanceId, driver, enabled: true, probe: { status: "ready", installed: true, auth: { status: "authenticated" }, models: models.map((slug) => ({ slug, name: slug })) } }) as unknown as ServerProviderEntry;

function makeFakeClient(remoteSettings: Partial<HostSettings> = {}): HostClient {
  return {
    getSnapshot: () => ({ connection: "open", state: { cards: {}, providers: [], projects: [], bots: {} } }),
    subscribe: () => () => {},
    setDocumentHidden: () => {},
    multiAccountSettings: () => true,
    watchHostStatus: (cb: (status: unknown) => void) => { cb({ multiAccountSettings: true }); return () => {}; },
    watchSettings: (cb: (settings: HostSettings | null) => void) => { cb(EMPTY_SETTINGS as unknown as HostSettings); return () => {}; },
    watchMachineSettings: (_m: MachineRef, cb: (s: { status: "live"; settings: HostSettings }) => void) => {
      cb({ status: "live", settings: { ...EMPTY_SETTINGS, ...remoteSettings } as unknown as HostSettings });
      return () => {};
    },
  } as unknown as HostClient;
}

let container: HTMLDivElement;
let root: ReturnType<typeof createRoot>;
let seen: ReturnType<typeof useThreadModelSelection> | undefined;

function Probe({ machine, entries }: { readonly machine: MachineRef | null; readonly entries: ServerProviderEntry[] | null }) {
  seen = useThreadModelSelection({
    card: null,
    newTarget: { machine, selectionMachineKey: machine?.nodeId ?? "", projectId: null, cwd: null, modelSelection: null, modelKey: "", workspaceStrategy: undefined, additionalWorkspaceRoots: [], namedWorkspace: null } as unknown as Parameters<typeof useThreadModelSelection>[0]["newTarget"],
    providerEntries: entries,
  });
  return null;
}

function renderProbe(client: HostClient, machine: MachineRef | null, entries: ServerProviderEntry[] | null) {
  act(() => { root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><Probe machine={machine} entries={entries} /></HostProvider>); });
}

beforeEach(() => { localStorage.clear(); seen = undefined; container = document.createElement("div"); document.body.appendChild(container); root = createRoot(container); });
afterEach(() => { act(() => root.unmount()); container.remove(); localStorage.clear(); vi.restoreAllMocks(); });

describe("useThreadModelSelection remote fallback & remote accounts (#4)", () => {
  it("falls back to the remote machine's healthy provider once its catalog loads", () => {
    writePersistedLastUsedModel({ instanceId: "claude-local-only", model: "claude-sonnet" });
    const client = makeFakeClient();
    renderProbe(client, REMOTE_STUDIO, null);
    expect(seen?.newSelection).toBeNull();
    renderProbe(client, REMOTE_STUDIO, [providerEntry("codex")]);
    expect(seen?.newSelection).toEqual({ instanceId: "codex", model: "gpt-6.1-sol" });
  });

  it("respects the remote machine's default and paused accounts instead of local prefs", () => {
    writePersistedLastUsedModel({ instanceId: "codex", model: "gpt-6.1-sol" });
    const entries = [providerEntry("codex"), providerEntry("codex-work", "codex")];
    renderProbe(makeFakeClient({ driverDefaultAccounts: { codex: "codex-work" }, pausedAccounts: { codex: ["codex"] } }), REMOTE_STUDIO, entries);
    expect(seen?.newSelection).toEqual({ instanceId: "codex-work", model: "gpt-6.1-sol" });
  });

  it("never resurrects a paused savedDefault or cross-machine picked selection on a remote machine", () => {
    const entries = [providerEntry("codex"), providerEntry("codex-work", "codex")];
    const client = makeFakeClient({ driverDefaultAccounts: { codex: "codex-work" }, pausedAccounts: { codex: ["codex"] } });
    renderProbe(client, null, entries);
    act(() => { seen?.setNewSelection({ instanceId: "codex", model: "gpt-6.1-sol" }); });
    renderProbe(client, REMOTE_STUDIO, entries);
    expect(seen?.newSelection).toEqual({ instanceId: "codex-work", model: "gpt-6.1-sol" });
    renderProbe(makeFakeClient({ pausedAccounts: { codex: ["codex"] } }), REMOTE_STUDIO, [providerEntry("codex")]);
    expect(seen?.newSelection).toBeNull();
  });
});
