// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { HostSettings } from "@goat2/contracts-rs";
import { PhoneUseSetupDialog } from "./PhoneUseSetupDialog.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root | null = null;
let host: HTMLDivElement | null = null;
afterEach(() => {
  if (root) act(() => root?.unmount());
  root = null;
  host?.remove();
  host = null;
});

function fakeClient(initial: { hostStatus: string; agentAccessEnabled: boolean; devices: unknown[] }, disabled: string[] = []) {
  const state = { ...initial };
  const sent: unknown[] = [];
  const settings = { disabledBuiltInSkills: disabled, computerUseEnabled: false } as unknown as HostSettings;
  const client = {
    command: vi.fn(async (body: { request: Record<string, unknown> }) => {
      sent.push(body.request);
      if (body.request["kind"] === "configure") {
        if (body.request["enableDeviceSupport"] === true) state.hostStatus = "ready";
        if (body.request["enableAgentDeviceAccess"] === true) state.agentAccessEnabled = true;
      }
      return { ok: true, value: { deviceSettings: { ...state, sessions: [] } } };
    }),
    updateSettings: vi.fn(async () => ({ ok: true })),
    watchSettings: vi.fn((cb: (s: HostSettings | null) => void) => {
      cb(settings);
      return () => {};
    }),
  };
  return { client, sent };
}

async function render(client: ReturnType<typeof fakeClient>["client"]) {
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  await act(async () => {
    root?.render(<PhoneUseSetupDialog open onClose={() => {}} client={client as never} />);
    await Promise.resolve();
    await Promise.resolve();
  });
  return host;
}

const row = (el: HTMLElement, id: string) => el.querySelector<HTMLElement>(`[data-setup-row="${id}"]`);

describe("PhoneUseSetupDialog", () => {
  it("is ready with Computer Use off: it never reads or mentions Computer Use", async () => {
    const { client } = fakeClient({
      hostStatus: "ready",
      agentAccessEnabled: true,
      devices: [{ name: "Pixel 9", booted: true, physical: true }],
    });
    const el = await render(client);
    expect(el.querySelector("[data-setup-progress]")?.textContent).toBe("3 / 3 ready");
    expect(el.querySelector("[data-setup-all-set]")?.textContent).toBe("All set");
    expect(el.textContent?.toLowerCase()).not.toContain("computer use");
  });

  it("turns on device support and allows agent phone access with one action each", async () => {
    const { client, sent } = fakeClient(
      { hostStatus: "disabled", agentAccessEnabled: false, devices: [{ name: "iPhone 17", booted: true, physical: false }] },
      ["phone-use"],
    );
    const el = await render(client);
    expect(row(el, "runtime")?.querySelector("button")?.textContent).toBe("Turn on");
    expect(row(el, "access")?.textContent).toContain("The Phone Use skill is turned off");
    await act(async () => {
      row(el, "runtime")?.querySelector("button")?.click();
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(sent).toContainEqual({ kind: "configure", enableDeviceSupport: true });
    await vi.waitFor(() => expect(row(el, "runtime")?.dataset["setupStatus"]).toBe("ready"));
    await act(async () => {
      row(el, "access")?.querySelector("button")?.click();
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(sent).toContainEqual({ kind: "configure", enableAgentDeviceAccess: true });
    expect(client.updateSettings).toHaveBeenCalledWith({ disabledBuiltInSkills: [] });
  });

  it("asks the device service to list again for a missing phone", async () => {
    const { client, sent } = fakeClient({ hostStatus: "ready", agentAccessEnabled: true, devices: [] });
    const el = await render(client);
    const check = row(el, "device")?.querySelector("button");
    expect(check?.textContent).toBe("Check again");
    await act(async () => {
      check?.click();
      await Promise.resolve();
    });
    expect(sent).toContainEqual({ kind: "list" });
  });
});

