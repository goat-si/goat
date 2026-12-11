// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { DEFAULT_CLIENT_SETTINGS } from "@goat2/contracts";
import * as entities from "./state/entities";
import { __setClientSettingsForTests } from "./hooks/useSettings";
import { GOAT2_ENVIRONMENT_ID } from "./environment";
import { __resetNewThreadDraftForTests, GOAT2_SCRATCH_PROJECT_ID, setGoat2HostProjects, targetNewThread } from "./newThreadDraft";
import { ProjectId } from "@goat2/contracts";
import { NewThreadHero } from "./NewThreadHero";
import { HostProvider } from "./host/HostProvider";
import type { HostClient } from "./host/client";

vi.mock("./components/ui/combobox", () => ({
  Combobox: ({ open, onOpenChange, items }: any) => <div>
    <button data-test-picker onClick={() => onOpenChange(!open)}>toggle</button>
    {open && items.map((item: { value: string; label: string }) => <span key={item.value} data-test-item>{item.label}</span>)}
  </div>,
  ComboboxEmpty: () => null, ComboboxItem: () => null, ComboboxList: () => null,
  ComboboxPopup: () => null, ComboboxSearchInput: () => null, ComboboxTrigger: () => null,
  useComboboxFilter: () => ({ contains: () => true }),
}));

afterEach(() => { vi.restoreAllMocks(); __resetNewThreadDraftForTests(); document.body.innerHTML = ""; });

it("does not read thread shells while closed and captures current activity order on opening", async () => {
  (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
  Object.defineProperty(window, "matchMedia", { configurable: true, value: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }) });
  const settings = __setClientSettingsForTests({ ...DEFAULT_CLIENT_SETTINGS, sidebarProjectSortOrder: "updated_at" });
  const project = (id: string) => ({ id, title: id, workspaceRoot: `/projects/${id}`, defaultModelSelection: null, scripts: [], createdAt: "2026-01-01T00:00:00Z", updatedAt: "2026-01-01T00:00:00Z" } as unknown as Parameters<typeof setGoat2HostProjects>[0][number]);
  setGoat2HostProjects([project("Alpha"), project("Beta")]);
  targetNewThread({ environmentId: GOAT2_ENVIRONMENT_ID, projectId: ProjectId.make(GOAT2_SCRATCH_PROJECT_ID) });
  let latest = "Beta";
  const shells = vi.spyOn(entities, "useThreadShells").mockImplementation((enabled = true) => enabled ? ["Alpha", "Beta"].map((id) => ({ environmentId: GOAT2_ENVIRONMENT_ID, projectId: id, archivedAt: null, createdAt: "2026-01-01T00:00:00Z", updatedAt: id === latest ? "2026-12-01T00:00:00Z" : "2026-02-01T00:00:00Z" })) as unknown as ReturnType<typeof entities.useThreadShells> : []);
  const container = document.createElement("div"); document.body.append(container);
  const root = createRoot(container);
  try {
    await act(async () => root.render(<NewThreadHero />));
    expect(shells).toHaveBeenLastCalledWith(false);
    latest = "Alpha";
    await act(async () => container.querySelector<HTMLButtonElement>("[data-test-picker]")!.click());
    expect(shells).toHaveBeenLastCalledWith(true);
    const labels = () => [...container.querySelectorAll("[data-test-item]")].map((node) => node.textContent);
    expect(labels().filter((name) => name === "Alpha" || name === "Beta")).toEqual(["Alpha", "Beta"]);
    latest = "Beta";
    await act(async () => root.render(<NewThreadHero />));
    expect(labels().filter((name) => name === "Alpha" || name === "Beta")).toEqual(["Alpha", "Beta"]);
    await act(async () => container.querySelector<HTMLButtonElement>("[data-test-picker]")!.click());
    expect(shells).toHaveBeenLastCalledWith(false);
    await act(async () => container.querySelector<HTMLButtonElement>("[data-test-picker]")!.click());
    expect(labels().filter((name) => name === "Alpha" || name === "Beta")).toEqual(["Beta", "Alpha"]);
  } finally { act(() => root.unmount()); settings[Symbol.dispose](); }
});

it("skips card enumeration when thread shells are disabled", async () => {
  (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
  let scans = 0;
  const cards = new Proxy({}, { ownKeys(target) { scans++; return Reflect.ownKeys(target); } });
  const client = { subscribe: () => () => {}, getSnapshot: () => ({ state: { cards } }), setDocumentHidden: () => {} } as unknown as HostClient;
  function Probe({ enabled }: { enabled?: boolean | undefined }) {
    entities.useThreadShells(enabled);
    return null;
  }
  const container = document.createElement("div");
  const root = createRoot(container);
  const render = (enabled?: boolean) => root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><Probe enabled={enabled} /></HostProvider>);
  try {
    await act(async () => render(false));
    expect(scans).toBe(0);
    await act(async () => render(true));
    expect(scans).toBe(1);
    await act(async () => render(false));
    expect(scans).toBe(1);
    await act(async () => render());
    expect(scans).toBe(2);
  } finally { act(() => root.unmount()); }
});
