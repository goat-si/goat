// @vitest-environment jsdom
import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { DEMO_REGISTRY, demoProviderEntries } from "../host/fakeProviders.ts";
import { HostProvider, type HostContextValue } from "../host/HostProvider.tsx";
import { DEFAULT_UI, type UiState } from "../ui-state/uiState.ts";
import { ProvidersProvider } from "./context.tsx";
import type { HostProviderPort } from "./hostProviderPort.ts";
import { ProviderDetail } from "./ProviderDetail.tsx";
import { ProvidersMode } from "./ProvidersMode.tsx";
import { addedProviders } from "./view.ts";
import type { ServerProviderEntry } from "./wire.ts";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";

const confirmDialogMock = vi.fn<(message: string, options?: unknown) => Promise<boolean>>();

vi.mock("../surfaces.ts", () => ({
  confirmDialog: (message: string, options?: unknown) => confirmDialogMock(message, options),
}));

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const NOW = Date.parse("2026-11-30T12:00:00.000Z");
const AT = "2026-11-30T11:55:00.000Z";

let activeRoot: Root | null = null;
let activeHost: HTMLDivElement | null = null;

afterEach(() => {
  if (activeRoot) {
    const root = activeRoot;
    act(() => root.unmount());
    activeRoot = null;
  }
  if (activeHost) {
    activeHost.remove();
    activeHost = null;
  }
  vi.useRealTimers();
  confirmDialogMock.mockReset();
});

function mount(node: React.ReactNode): HTMLDivElement {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  activeHost = container;
  activeRoot = root;
  act(() => {
    root.render(node);
  });
  return container;
}

function setInputValue(input: HTMLInputElement, value: string): void {
  const setter = Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, "value")?.set;
  setter?.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

interface ReactivePortHandle {
  port: HostProviderPort;
  call: ReturnType<typeof vi.fn<(method: string, payload: unknown) => Promise<unknown>>>;
  emit: (next: ServerProviderEntry[]) => void;
}

function makeReactivePort(
  initialEntries: ServerProviderEntry[],
  customCall?: (method: string, payload: unknown) => Promise<unknown>,
): ReactivePortHandle {
  let entries = initialEntries.map((entry) => ({ ...entry }));
  const listeners = new Set<(list: ServerProviderEntry[]) => void>();
  const emit = (next: ServerProviderEntry[]) => {
    entries = next.map((entry) => ({ ...entry }));
    for (const listener of listeners) listener(entries);
  };

  const call = vi.fn<(method: string, payload: unknown) => Promise<unknown>>(async (method, payload) => {
    if (customCall) {
      const result = await customCall(method, payload);
      if (result !== undefined) return result;
    }
    if (method === "goat2.setProviderInstance" && payload && typeof payload === "object") {
      const body = payload as {
        instanceId?: string;
        driver?: string;
        enabled?: boolean;
        displayName?: string;
        acpAgentId?: string;
      };
      if (body.instanceId) {
        const exists = entries.some((entry) => entry.instanceId === body.instanceId);
        if (exists) {
          emit(
            entries.map((entry) =>
              entry.instanceId === body.instanceId
                ? {
                    ...entry,
                    enabled: body.enabled ?? entry.enabled,
                    ...(body.displayName !== undefined ? { displayName: body.displayName } : {}),
                    ...(body.acpAgentId !== undefined ? { acpAgentId: body.acpAgentId } : {}),
                  }
                : entry,
            ),
          );
        } else if (body.driver) {
          const template = entries[0]!;
          emit([
            ...entries,
            {
              ...template,
              instanceId: body.instanceId,
              driver: body.driver,
              enabled: body.enabled ?? true,
              ...(body.displayName ? { displayName: body.displayName } : {}),
              ...(body.acpAgentId ? { acpAgentId: body.acpAgentId } : {}),
            },
          ]);
        }
      }
      return {};
    }
    if (method === "goat2.deleteProviderInstance" && payload && typeof payload === "object") {
      const { instanceId } = payload as { instanceId?: string };
      if (instanceId) emit(entries.filter((entry) => entry.instanceId !== instanceId));
      return {};
    }
    if (method === "server.searchAcpRegistry") {
      return { agents: [] };
    }
    return {};
  });

  const port = {
    subscribe: (listener: (list: ServerProviderEntry[]) => void) => {
      listeners.add(listener);
      listener(entries);
      return () => {
        listeners.delete(listener);
      };
    },
    onRefused: () => () => {},
    watchState: () => () => {},
    call: call as HostProviderPort["call"],
  } as unknown as HostProviderPort;

  return { port, call, emit };
}

function mountProvidersMode(options?: {
  entries?: ServerProviderEntry[];
  initialUi?: Partial<UiState>;
  customCall?: (method: string, payload: unknown) => Promise<unknown>;
}) {
  const entries = options?.entries ?? demoProviderEntries(AT);
  const handle = makeReactivePort(entries, options?.customCall);
  const hostValue = { client: { setDocumentHidden: () => {} }, now: () => new Date(NOW) } as unknown as HostContextValue;
  let currentUi: UiState = { ...DEFAULT_UI, mode: "settings", ...options?.initialUi };

  function Harness() {
    const [ui, setUiState] = useState<UiState>(currentUi);
    const setUi = (patch: Partial<UiState> | ((s: UiState) => Partial<UiState>)) => {
      setUiState((prev) => {
        const resolved = typeof patch === "function" ? patch(prev) : patch;
        const next = { ...prev, ...resolved };
        currentUi = next;
        return next;
      });
    };
    return (
      <HostProvider value={hostValue}>
        <ProvidersProvider port={handle.port}>
          <ProvidersMode ui={ui} setUi={setUi} top={null} rail={null} nav={null} />
        </ProvidersProvider>
      </HostProvider>
    );
  }

  const container = mount(<Harness />);
  return {
    container,
    call: handle.call,
    emit: handle.emit,
    getUi: () => currentUi,
  };
}

describe("ProvidersMode language", () => {
  it("updates the mounted provider header immediately on language change", async () => {
    await loadWebLocale("ko");
    try {
      act(() => setWebLocaleForTest("en"));
      const { container } = mountProvidersMode();
      const header = () => container.querySelector("[data-provider-state]")?.textContent ?? "";
      expect(header()).toContain("checked");
      act(() => setWebLocaleForTest("ko"));
      expect(header()).toContain("확인함");
    } finally {
      act(() => setWebLocaleForTest(null));
    }
  });
  it("renders the sidebar, states and detail from the catalog in Korean and back in English", async () => {
    await loadWebLocale("ko");
    try {
      act(() => setWebLocaleForTest("ko"));
      const { container } = mountProvidersMode();
      const sidebar = container.querySelector<HTMLElement>('nav[aria-label="프로바이더"]');
      expect(sidebar).not.toBeNull();
      expect(container.querySelector("[data-add-provider-row]")?.textContent).toBe("프로바이더 추가");
      expect(container.querySelector<HTMLInputElement>('input[aria-label="프로바이더 검색"]')).not.toBeNull();
      expect(container.querySelector("[data-provider-state]")?.textContent).toContain("확인함");
      expect(container.querySelector('[data-provider-action="check"]')?.textContent).toBe("확인");
      act(() => setWebLocaleForTest("en"));
      expect(container.querySelector("[data-add-provider-row]")?.textContent).toBe("Add a provider");
      expect(container.querySelector('[data-provider-action="check"]')?.textContent).toBe("Check");
    } finally {
      act(() => setWebLocaleForTest(null));
    }
  });

  it("rebuilds the Add a provider catalog when the language changes (light check d00f50e044e P2)", async () => {
    await loadWebLocale("ko");
    try {
      act(() => setWebLocaleForTest("en"));
      const { container } = mountProvidersMode({ initialUi: { settingsSearch: { view: "add" } } });
      const catalog = () => container.querySelector("[data-provider-catalog]")?.textContent ?? "";
      const badges = [
        ["Added", "추가됨"],
        ["Installed", "설치됨"],
        ["Not installed", "설치 안 됨"],
        ["Cloud", "클라우드"],
      ].filter(([english]) => catalog().includes(english!));
      expect(badges.length).toBeGreaterThan(0);
      act(() => setWebLocaleForTest("ko"));
      for (const [, korean] of badges) expect(catalog()).toContain(korean);
    } finally {
      act(() => setWebLocaleForTest(null));
    }
  });
});

describe("ProvidersMode UX requirements", () => {
  describe("Requirement 1: + Add a provider directly in-flow underneath the last provider row", () => {
    it("renders [data-add-provider-row] inside [data-providers-list] immediately after the last provider row with no flex spacer", () => {
      const entries = demoProviderEntries(AT);
      const expectedAdded = addedProviders(entries, []).filter((entry) => entry.instanceId !== "codex-2"); // Codex has two accounts and one row.
      const { container } = mountProvidersMode({ entries });

      const sidebar = container.querySelector<HTMLElement>("[data-providers-sidebar]");
      const list = container.querySelector<HTMLDivElement>("[data-providers-list]");
      const addButton = container.querySelector<HTMLButtonElement>("[data-add-provider-row]");

      expect(sidebar).not.toBeNull();
      expect(list).not.toBeNull();
      expect(addButton).not.toBeNull();
      expect(list!.contains(addButton)).toBe(true);
      expect(addButton!.textContent).toContain("Add a provider");

      // [data-providers-list] is the final child of the sidebar (no bottom-pinned footer sibling).
      expect(sidebar!.lastElementChild).toBe(list);

      const children = Array.from(list!.children) as HTMLElement[];
      const providerRows = Array.from(list!.querySelectorAll<HTMLButtonElement>("[data-provider-row]"));
      expect(providerRows.map((row) => row.getAttribute("data-provider-row"))).toEqual(
        expectedAdded.map((entry) => entry.instanceId),
      );

      // Exact in-flow order: all configured provider rows, immediately followed by the divider/wrapper holding [data-add-provider-row].
      expect(children).toHaveLength(expectedAdded.length + 1);
      const lastRow = children[children.length - 2]!;
      const addWrapper = children[children.length - 1]!;
      expect(lastRow.getAttribute("data-provider-row")).toBe(expectedAdded[expectedAdded.length - 1]!.instanceId);
      expect(addWrapper.contains(addButton)).toBe(true);
      expect(addWrapper.style.flex).not.toBe("1 1 0%");
      expect(addWrapper.style.flexGrow).not.toBe("1");

      // Confirm no flex: 1 1 0% spacer exists anywhere inside [data-providers-list].
      for (const child of children) {
        expect(child.style.flex).not.toBe("1 1 0%");
        expect(child.style.flexGrow).not.toBe("1");
      }
    });

    it('switches ui.settingsSearch to { view: "add" } and opens [data-provider-catalog] when clicking "Add a provider"', async () => {
      const { container, getUi } = mountProvidersMode();
      const addButton = container.querySelector<HTMLButtonElement>("[data-add-provider-row]");
      expect(addButton).not.toBeNull();
      expect(container.querySelector("[data-provider-catalog]")).toBeNull();

      await act(async () => {
        addButton!.click();
        await Promise.resolve();
      });

      expect(getUi().settingsSearch).toEqual({ view: "add" });
      expect(container.querySelector("[data-provider-catalog]")).not.toBeNull();
      expect(addButton!.getAttribute("aria-current")).toBe("page");
    });
  });

  describe("Requirement 2: Search-to-Add in Search providers", () => {
    it("does not call server.searchAcpRegistry on initial mount while Search providers is empty", async () => {
      vi.useFakeTimers();
      const { call } = mountProvidersMode();

      await act(async () => {
        vi.advanceTimersByTime(500);
        await Promise.resolve();
      });

      expect(call).not.toHaveBeenCalledWith("server.searchAcpRegistry", expect.anything());
    });

    it('surfaces installed-not-added provider "grok" in Available to add, and clicking it enables, selects, and clears search', async () => {
      const { container, call, getUi } = mountProvidersMode();
      const searchInput = container.querySelector<HTMLInputElement>('input[aria-label="Search providers"]');
      expect(searchInput).not.toBeNull();

      act(() => {
        setInputValue(searchInput!, "grok");
      });

      const addableSection = container.querySelector<HTMLDivElement>("[data-providers-search-addable]");
      expect(addableSection).not.toBeNull();
      expect(addableSection!.textContent).toContain("Available to add");

      const grokItem = container.querySelector<HTMLButtonElement>('[data-search-add-item="grok"]');
      expect(grokItem).not.toBeNull();
      expect(grokItem!.textContent).toContain("Grok");
      expect(grokItem!.textContent).toContain("+ Add");
      expect(container.querySelector("[data-add-provider-row]")).toBeNull();

      await act(async () => {
        grokItem!.click();
        await Promise.resolve();
      });

      expect(call).toHaveBeenCalledWith("goat2.setProviderInstance", {
        instanceId: "grok",
        driver: "grok",
        enabled: true,
      });
      expect(getUi().settingsSearch).toEqual({ instanceId: "grok" });
      expect(searchInput!.value).toBe("");
      expect(container.querySelector('[data-provider-detail="grok"]')).not.toBeNull();
      expect(container.querySelector("[data-add-provider-row]")).not.toBeNull();
    });

    it('surfaces matching ACP registry agent "qwen" after debounce and prepares + adds + selects Qwen Code on click', async () => {
      vi.useFakeTimers();
      const { container, call, getUi } = mountProvidersMode({
        customCall: async (method) => {
          if (method === "server.searchAcpRegistry") return { agents: DEMO_REGISTRY };
          return undefined;
        },
      });
      const searchInput = container.querySelector<HTMLInputElement>('input[aria-label="Search providers"]')!;

      act(() => {
        setInputValue(searchInput, "qwen");
      });

      expect(call).not.toHaveBeenCalledWith("server.searchAcpRegistry", expect.anything());

      await act(async () => {
        vi.advanceTimersByTime(260);
        await Promise.resolve();
      });

      expect(call).toHaveBeenCalledWith("server.searchAcpRegistry", { query: "qwen", limit: 20 });

      const qwenItem = container.querySelector<HTMLButtonElement>('[data-search-add-item="acp:qwen-code"]');
      expect(qwenItem).not.toBeNull();
      expect(qwenItem!.textContent).toContain("Qwen Code");
      expect(qwenItem!.textContent).toContain("+ Add");

      await act(async () => {
        qwenItem!.click();
        await Promise.resolve();
        await Promise.resolve();
      });

      expect(call).toHaveBeenCalledWith("server.prepareAcpRegistryAgent", { agentId: "qwen-code" });
      expect(call).toHaveBeenCalledWith("goat2.setProviderInstance", {
        instanceId: "acpRegistry_qwen_code",
        driver: "acpRegistry",
        createOnly: true,
        acpAgentId: "qwen-code",
        enabled: true,
        displayName: "Qwen Code",
      });
      expect(getUi().settingsSearch).toEqual({ instanceId: "acpRegistry_qwen_code" });
      expect(searchInput.value).toBe("");
    });

    it('surfaces local preset "Oh My Pi" when searching "omp" and adds it with config { source: "local" }', async () => {
      const { container, call, getUi } = mountProvidersMode();
      const searchInput = container.querySelector<HTMLInputElement>('input[aria-label="Search providers"]')!;

      act(() => {
        setInputValue(searchInput, "omp");
      });

      const ompItem = container.querySelector<HTMLButtonElement>('[data-search-add-item="preset:omp"]');
      expect(ompItem).not.toBeNull();
      expect(ompItem!.textContent).toContain("Oh My Pi");
      expect(ompItem!.textContent).toContain("+ Add");

      await act(async () => {
        ompItem!.click();
        await Promise.resolve();
      });

      expect(call).toHaveBeenCalledWith("goat2.setProviderInstance", {
        instanceId: "acpRegistry_oh_my_pi",
        driver: "acpRegistry",
        createOnly: true,
        acpAgentId: "omp",
        enabled: true,
        displayName: "Oh My Pi",
        config: { source: "local" },
      });
      expect(getUi().settingsSearch).toEqual({ instanceId: "acpRegistry_oh_my_pi" });
      expect(searchInput.value).toBe("");
    });

    it('renders "No matching providers." + custom fallback for non-matching query and opens pre-filled custom ACP form', async () => {
      const { container } = mountProvidersMode();
      const searchInput = container.querySelector<HTMLInputElement>('input[aria-label="Search providers"]')!;

      act(() => {
        setInputValue(searchInput, "MyCustomAgent");
      });

      const list = container.querySelector<HTMLDivElement>("[data-providers-list]")!;
      expect(list.textContent).toContain("No matching providers.");

      const customButton = container.querySelector<HTMLButtonElement>("[data-search-add-custom]");
      expect(customButton).not.toBeNull();
      expect(customButton!.textContent).toContain("Add \u201cMyCustomAgent\u201d");

      await act(async () => {
        customButton!.click();
        await Promise.resolve();
      });

      expect(container.querySelector("[data-provider-catalog]")).not.toBeNull();
      expect(container.querySelector("[data-custom-acp-form]")).not.toBeNull();
      const customNameInput = container.querySelector<HTMLInputElement>('input[aria-label="Custom agent name"]');
      expect(customNameInput).not.toBeNull();
      expect(customNameInput!.value).toBe("MyCustomAgent");
      expect(searchInput.value).toBe("");
    });

    it('clears the query and restores the in-flow "+ Add a provider" row when clicking Clear search', () => {
      const { container } = mountProvidersMode();
      const searchInput = container.querySelector<HTMLInputElement>('input[aria-label="Search providers"]')!;

      expect(container.querySelector('button[aria-label="Clear search"]')).toBeNull();

      act(() => {
        setInputValue(searchInput, "grok");
      });

      const clearButton = container.querySelector<HTMLButtonElement>('button[aria-label="Clear search"]');
      expect(clearButton).not.toBeNull();
      expect(container.querySelector("[data-add-provider-row]")).toBeNull();

      act(() => {
        clearButton!.click();
      });

      expect(searchInput.value).toBe("");
      expect(container.querySelector('button[aria-label="Clear search"]')).toBeNull();
      expect(container.querySelector("[data-providers-search-addable]")).toBeNull();
      expect(container.querySelector("[data-search-add-custom]")).toBeNull();
      expect(container.querySelector("[data-add-provider-row]")).not.toBeNull();
    });

    it("derives customNonce from current settingsSearch state so history/remount never collides", async () => {
      const { container, getUi } = mountProvidersMode({
        initialUi: { settingsSearch: { view: "add", customName: "FirstAgent", customNonce: "1" } },
      });
      const firstInput = container.querySelector<HTMLInputElement>('input[aria-label="Custom agent name"]');
      expect(firstInput?.value).toBe("FirstAgent");

      const searchInput = container.querySelector<HTMLInputElement>('input[aria-label="Search providers"]')!;
      act(() => {
        setInputValue(searchInput, "SecondAgent");
      });

      const customButton = container.querySelector<HTMLButtonElement>("[data-search-add-custom]")!;
      await act(async () => {
        customButton.click();
        await Promise.resolve();
      });

      expect(getUi().settingsSearch).toEqual({ view: "add", customName: "SecondAgent", customNonce: "2" });
      const secondInput = container.querySelector<HTMLInputElement>('input[aria-label="Custom agent name"]');
      expect(secondInput?.value).toBe("SecondAgent");
    });

    it("does not surface addable presets or call searchAcpRegistry while provider entries are still loading", async () => {
      vi.useFakeTimers();
      const call = vi.fn<(method: string, payload: unknown) => Promise<unknown>>(async () => ({ agents: DEMO_REGISTRY }));
      const pendingPort = {
        subscribe: () => () => {},
        onRefused: () => () => {},
        watchState: () => () => {},
        call: call as HostProviderPort["call"],
      } as unknown as HostProviderPort;
      const hostValue = { client: { setDocumentHidden: () => {} }, now: () => new Date(NOW) } as unknown as HostContextValue;

      const container = mount(
        <HostProvider value={hostValue}>
          <ProvidersProvider port={pendingPort}>
            <ProvidersMode ui={{ ...DEFAULT_UI, mode: "settings" }} setUi={() => {}} top={null} rail={null} nav={null} />
          </ProvidersProvider>
        </HostProvider>,
      );

      const searchInput = container.querySelector<HTMLInputElement>('input[aria-label="Search providers"]')!;
      act(() => {
        setInputValue(searchInput, "omp");
      });

      await act(async () => {
        vi.advanceTimersByTime(300);
        await Promise.resolve();
      });

      expect(container.querySelector("[data-providers-search-addable]")).toBeNull();
      expect(call).not.toHaveBeenCalledWith("server.searchAcpRegistry", expect.anything());
      const customButton = container.querySelector<HTMLButtonElement>("[data-search-add-custom]");
      expect(customButton?.disabled).toBe(true);
    });
  });

  describe("Requirement 3: Direct visible Check and Remove / Delete buttons (no More popover)", () => {
    it("renders direct Check and Remove buttons for built-in default provider (codex) with zero More menu, checks, and removes from sidebar", async () => {
      const { container, call, getUi } = mountProvidersMode({
        initialUi: { settingsSearch: { instanceId: "codex" } },
      });

      expect(container.querySelector('button[aria-label="More"]')).toBeNull();
      expect(container.querySelector('[role="menu"]')).toBeNull();
      expect(container.querySelector('[data-provider-action="delete"]')).toBeNull();

      const checkButton = container.querySelector<HTMLButtonElement>('[data-provider-action="check"]');
      const removeButton = container.querySelector<HTMLButtonElement>('[data-provider-action="remove"]');
      expect(checkButton).not.toBeNull();
      expect(checkButton!.textContent).toBe("Check");
      expect(removeButton).not.toBeNull();
      expect(removeButton!.textContent).toBe("Remove");

      await act(async () => {
        checkButton!.click();
        await Promise.resolve();
      });
      expect(call).toHaveBeenCalledWith("server.refreshProviders", { instanceId: "codex" });

      expect(container.querySelector('[data-provider-row="codex"]')).not.toBeNull();

      await act(async () => {
        removeButton!.click();
        await Promise.resolve();
      });

      expect(call).toHaveBeenCalledWith(
        "goat2.setProviderInstance",
        expect.objectContaining({
          instanceId: "codex",
          driver: "codex",
          enabled: false,
          displayName: "Personal",
        }),
      );
      expect(getUi().providersHidden).toContain("codex");
      // Its other account keeps the row.
      expect(container.querySelector('[data-provider-row="codex"]')!.textContent).toBe("Codex \u00b7 WorkReady \u00b7 ChatGPT Team");
    });

    it('invokes onRemoved("codex") directly when clicking Remove on ProviderDetail', async () => {
      const entries = demoProviderEntries(AT);
      const codex = entries.find((entry) => entry.instanceId === "codex")!;
      const handle = makeReactivePort(entries);
      const onRemoved = vi.fn<(instanceId: string) => void>();

      const container = mount(
        <ProvidersProvider port={handle.port}>
          <ProviderDetail
            entry={codex}
            now={NOW}
            onKeptOff={() => {}}
            onRemoved={onRemoved}
            onSelect={() => {}}
          />
        </ProvidersProvider>,
      );

      expect(container.querySelector('button[aria-label="More"]')).toBeNull();
      expect(container.querySelector('[role="menu"]')).toBeNull();

      const removeButton = container.querySelector<HTMLButtonElement>('[data-provider-action="remove"]');
      expect(removeButton).not.toBeNull();

      await act(async () => {
        removeButton!.click();
        await Promise.resolve();
      });

      expect(handle.call).toHaveBeenCalledWith(
        "goat2.setProviderInstance",
        expect.objectContaining({ instanceId: "codex", driver: "codex", enabled: false }),
      );
      expect(onRemoved).toHaveBeenCalledWith("codex");
    });

    it('renders direct "Delete account" for codex-2 and "Delete agent" for acp-kimi-code with zero More menu', () => {
      const entries = demoProviderEntries(AT);
      const codex2 = entries.find((entry) => entry.instanceId === "codex-2")!;
      const kimi = entries.find((entry) => entry.instanceId === "acp-kimi-code")!;
      const handle = makeReactivePort(entries);

      const codexDom = mount(
        <ProvidersProvider port={handle.port}>
          <ProviderDetail
            entry={codex2}
            now={NOW}
            onKeptOff={() => {}}
            onRemoved={() => {}}
            onDeleted={() => {}}
            onSelect={() => {}}
          />
        </ProvidersProvider>,
      );

      expect(codexDom.querySelector('button[aria-label="More"]')).toBeNull();
      expect(codexDom.querySelector('[role="menu"]')).toBeNull();
      expect(codexDom.querySelector('[data-provider-action="remove"]')).toBeNull();
      const deleteAccountBtn = codexDom.querySelector<HTMLButtonElement>('[data-provider-action="delete"]');
      expect(deleteAccountBtn).not.toBeNull();
      expect(deleteAccountBtn!.textContent).toBe("Delete account");

      act(() => activeRoot!.unmount());
      activeRoot = null;
      activeHost!.remove();
      activeHost = null;

      const kimiDom = mount(
        <ProvidersProvider port={handle.port}>
          <ProviderDetail
            entry={kimi}
            now={NOW}
            onKeptOff={() => {}}
            onRemoved={() => {}}
            onDeleted={() => {}}
            onSelect={() => {}}
          />
        </ProvidersProvider>,
      );

      expect(kimiDom.querySelector('button[aria-label="More"]')).toBeNull();
      expect(kimiDom.querySelector('[role="menu"]')).toBeNull();
      expect(kimiDom.querySelector('[data-provider-action="remove"]')).toBeNull();
      const deleteAgentBtn = kimiDom.querySelector<HTMLButtonElement>('[data-provider-action="delete"]');
      expect(deleteAgentBtn).not.toBeNull();
      expect(deleteAgentBtn!.textContent).toBe("Delete agent");
    });

    it("calls confirmDialog, goat2.deleteProviderInstance, and onDeleted when Delete account is confirmed", async () => {
      confirmDialogMock.mockResolvedValueOnce(true);
      const entries = demoProviderEntries(AT);
      const codex2 = entries.find((entry) => entry.instanceId === "codex-2")!;
      const handle = makeReactivePort(entries);
      const onDeleted = vi.fn<(instanceId: string) => void>();

      const container = mount(
        <ProvidersProvider port={handle.port}>
          <ProviderDetail
            entry={codex2}
            now={NOW}
            onKeptOff={() => {}}
            onRemoved={() => {}}
            onDeleted={onDeleted}
            onSelect={() => {}}
          />
        </ProvidersProvider>,
      );

      const deleteBtn = container.querySelector<HTMLButtonElement>('[data-provider-action="delete"]')!;
      await act(async () => {
        deleteBtn.click();
        await Promise.resolve();
        await Promise.resolve();
      });

      expect(confirmDialogMock).toHaveBeenCalledTimes(1);
      expect(confirmDialogMock).toHaveBeenCalledWith(
        expect.stringContaining("account"),
        { variant: "destructive", initialFocus: "cancel" },
      );
      expect(handle.call).toHaveBeenCalledWith("goat2.deleteProviderInstance", { instanceId: "codex-2" });
      expect(onDeleted).toHaveBeenCalledWith("codex-2");
    });

    it("calls confirmDialog, goat2.deleteProviderInstance, and onDeleted when Delete agent is confirmed", async () => {
      confirmDialogMock.mockResolvedValueOnce(true);
      const entries = demoProviderEntries(AT);
      const kimi = entries.find((entry) => entry.instanceId === "acp-kimi-code")!;
      const handle = makeReactivePort(entries);
      const onDeleted = vi.fn<(instanceId: string) => void>();

      const container = mount(
        <ProvidersProvider port={handle.port}>
          <ProviderDetail
            entry={kimi}
            now={NOW}
            onKeptOff={() => {}}
            onRemoved={() => {}}
            onDeleted={onDeleted}
            onSelect={() => {}}
          />
        </ProvidersProvider>,
      );

      const deleteBtn = container.querySelector<HTMLButtonElement>('[data-provider-action="delete"]')!;
      await act(async () => {
        deleteBtn.click();
        await Promise.resolve();
        await Promise.resolve();
      });

      expect(confirmDialogMock).toHaveBeenCalledTimes(1);
      expect(confirmDialogMock).toHaveBeenCalledWith(
        expect.stringContaining("agent"),
        { variant: "destructive", initialFocus: "cancel" },
      );
      expect(handle.call).toHaveBeenCalledWith("goat2.deleteProviderInstance", { instanceId: "acp-kimi-code" });
      expect(onDeleted).toHaveBeenCalledWith("acp-kimi-code");
    });

    it("does NOT call goat2.deleteProviderInstance or onDeleted when confirmDialog returns false", async () => {
      confirmDialogMock.mockResolvedValueOnce(false);
      const entries = demoProviderEntries(AT);
      const codex2 = entries.find((entry) => entry.instanceId === "codex-2")!;
      const handle = makeReactivePort(entries);
      const onDeleted = vi.fn<(instanceId: string) => void>();

      const container = mount(
        <ProvidersProvider port={handle.port}>
          <ProviderDetail
            entry={codex2}
            now={NOW}
            onKeptOff={() => {}}
            onRemoved={() => {}}
            onDeleted={onDeleted}
            onSelect={() => {}}
          />
        </ProvidersProvider>,
      );

      const deleteBtn = container.querySelector<HTMLButtonElement>('[data-provider-action="delete"]')!;
      await act(async () => {
        deleteBtn.click();
        await Promise.resolve();
        await Promise.resolve();
      });

      expect(confirmDialogMock).toHaveBeenCalledTimes(1);
      expect(handle.call).not.toHaveBeenCalledWith("goat2.deleteProviderInstance", expect.anything());
      expect(onDeleted).not.toHaveBeenCalled();
    });
  });
});
