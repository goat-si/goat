// @vitest-environment jsdom
import { act, useEffect } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vitest";
import type { HostClient } from "../host/client.ts";
import { setWelcomeDefault } from "./welcomeSettings.ts";

const state = vi.hoisted(() => ({ client: null as unknown }));
vi.mock("../host/HostProvider.tsx", () => ({ useClient: () => state.client, useHostSelector: () => "open" }));
import { useWelcomeDefault } from "./useWelcomeDefault.ts";
(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

describe("useWelcomeDefault", () => {
  it("does not let a stale read overwrite a newer confirmed write", async () => {
    let resolveRead!: (result: unknown) => void;
    const pendingRead = new Promise((resolve) => { resolveRead = resolve; });
    const newer = { instanceId: "new", model: "m" };
    const client = { clientSettingsCommand: vi.fn().mockReturnValueOnce(pendingRead).mockResolvedValueOnce({ ok: true, value: { defaultModelSelection: newer } }) } as unknown as HostClient;
    state.client = client;
    const seen: unknown[] = [];
    function Harness() { const selection = useWelcomeDefault(); useEffect(() => { seen.push(selection); }, [selection]); return null; }
    const element = document.createElement("div");
    const root = createRoot(element);
    await act(async () => { root.render(<Harness />); });
    await act(async () => { await setWelcomeDefault(client, newer); });
    await act(async () => { resolveRead({ ok: true, value: { defaultModelSelection: { instanceId: "old", model: "m" } } }); await pendingRead; });
    expect(seen.at(-1)).toEqual(newer);
    act(() => root.unmount());
  });
});
