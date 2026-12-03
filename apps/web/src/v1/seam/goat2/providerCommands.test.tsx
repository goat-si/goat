// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { RegistryContext } from "@effect/atom-react";
import { AtomRegistry } from "effect/reactivity";
import { expect, it, vi } from "vitest";
import type { ServerProviderEntry } from "@goat2/contracts-rs";
import { demoProviderEntries } from "../../../host/fakeProviders.ts";
import { installProviderPort, type Goat2ProviderEntry } from "./providerPort.ts";
import { useV1ProviderCommands } from "./surfaces.ts";
import { resolveProviderSkillSourceKind } from "../../packages/client-runtime/src/providerSkills.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

it("recognizes plugin scope without exposing a private filesystem path", () => {
  expect(resolveProviderSkillSourceKind({ path: "codex://skill/plugin", scope: "plugin" })).toBe("app");
  expect(resolveProviderSkillSourceKind({ path: "claude://skill/plugin", scope: "app" })).toBe("app");
});

it("selects commands for the chosen provider and cwd and requests that workspace", async () => {
  const base = demoProviderEntries("2026-12-02T00:00:00.000Z").find((e) => e.instanceId === "codex")!;
  const entry = { ...base, probe: { ...base.probe, slashCommands: [{name: "machine"}] },
    workspaceSnapshots: [{ cwd: "/one", checkedAt: "2026-12-02T00:00:00.000Z", slashCommands: [{name: "local"}], skills: [] }] } as ServerProviderEntry;
  const entries = [entry] as unknown as ReadonlyArray<Goat2ProviderEntry>;
  const call = vi.fn(async () => ({ providers: entries }));
  installProviderPort({ subscribe: (listener) => { listener(entries); return () => {}; }, call, watch: () => () => {} });
  const registry = AtomRegistry.make();
  const node = document.createElement("div");
  const root = createRoot(node);
  function Subject({ cwd }: { cwd: string }) {
    const commands = useV1ProviderCommands(entry, cwd);
    return createElement("span", null, commands.commands.map((command) => command.name).join(","));
  }
  try {
    await act(async () => root.render(createElement(RegistryContext.Provider, { value: registry }, createElement(Subject, {cwd: "/one"}))));
    expect(node.textContent).toBe("local");
    await act(async () => root.render(createElement(RegistryContext.Provider, { value: registry }, createElement(Subject, {cwd: "/two"}))));
    expect(node.textContent).toBe("machine");
    expect(call).toHaveBeenCalledWith("server.refreshProviders", expect.objectContaining({ instanceId: "codex", cwd: "/two" }));
  } finally {
    act(() => root.unmount());
    registry.dispose();
    installProviderPort(null);
  }
});
