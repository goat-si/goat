// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { ProvidersProvider } from "./context.tsx";
import type { HostProviderPort } from "./hostProviderPort.ts";
import { ModelChip } from "./ModelChip.tsx";
import { ModelPicker } from "./ModelPickerPanel.tsx";
import type { ServerProviderEntry } from "./wire.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root | null = null;
const render = (node: ReactNode) => {
  const mounted = createRoot(document.body.appendChild(document.createElement("div")));
  root = mounted;
  act(() => mounted.render(node));
};
const makePort = (entries: ServerProviderEntry[]) => ({
  subscribe: (listener: (list: ReadonlyArray<ServerProviderEntry>) => void) => { listener(entries); return () => {}; },
  onRefused: () => () => {}, watchState: () => () => {}, call: vi.fn(),
}) as unknown as HostProviderPort;

beforeAll(() => import("./deferredModelPicker.ts").then((m) => m.ModelPicker.preload()));
afterEach(() => { act(() => root?.unmount()); root = null; document.body.innerHTML = ""; });

describe("retired providers", () => {
  const entries = demoProviderEntries("2026-11-30T11:55:00.000Z");

  it.each([["cursor", "Cursor"], ["gemini-cli", "Gemini CLI"]])("names a historical %s selection without its provider", (id, name) => {
    render(<ProvidersProvider port={makePort(entries)}>
      <ModelChip selection={{ instanceId: id, model: "default" }} onChange={vi.fn()} label="Thread" variant="field" />
    </ProvidersProvider>);
    expect(document.querySelector("[data-model-chip-label]")?.textContent).toContain(name);
  });

  it("does not offer retired providers advertised by an older host", () => {
    const base = entries.find((entry) => entry.instanceId === "codex")!;
    const advertised = [...entries,
      { ...base, instanceId: "cursor", driver: "cursor" },
      { ...base, instanceId: "gemini-cli", driver: "acpRegistry", acpAgentId: "gemini" },
    ];
    render(<ProvidersProvider port={makePort(advertised)}>
      <ModelPicker entries={advertised} selection={{ instanceId: "cursor", model: "auto" }}
        width={406} onPick={vi.fn()} onClose={vi.fn()} />
    </ProvidersProvider>);
    expect(document.querySelector('button[aria-label="Cursor"]')).toBeNull();
    expect(document.querySelector('button[aria-label="Gemini CLI"]')).toBeNull();
    expect(document.querySelector('[data-model-section="codex"]')).not.toBeNull();
  });
});
