// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { AsyncResult } from "effect/reactivity";
import { expect, it, vi } from "vite-plus/test";
import { GOAT2_NOTIFICATIONS_METHODS } from "@goat2/client/notifications";
import { FleetInterestSession } from "@goat2/client/fleet-interest";
import { HostExecutionMachineSetting } from "../../features/settings/HostExecutionMachineSetting";
import { useExecutionMachine } from "./useExecutionMachine";

const data = vi.hoisted(() => ({
  primary: "studio",
  call: vi.fn(),
}));
vi.mock("@effect/atom-react", () => ({ useAtomValue: () => data.primary }));
vi.mock("../goatBotHomeEnvironment", () => ({ mobileGoatBotHomeEnvironmentIdAtom: {} }));
vi.mock("../environments", () => ({
  useEnvironments: () => ({
    environments: ["studio", "lab"].map((environmentId) => ({
      environmentId,
      label: environmentId,
      connection: { phase: "connected" },
    })),
  }),
}));
vi.mock("../use-atom-command", () => ({ useAtomCommand: () => data.call }));
vi.mock("../hostNotificationSettingsReader", () => ({
  callGoat2NotificationsCommand: {},
}));
vi.mock("../../persistence/hot-shell-store", () => ({
  defaultHotShellKvStore: { getStringSync: () => null },
}));
vi.mock("react-native", () => import("../../features/terminal/rnDomTestDoubles.test-support"));
vi.mock("../../components/ui/AppText", async () => ({
  AppText: (await import("../../features/terminal/rnDomTestDoubles.test-support")).Text,
}));
vi.mock("../../features/settings/components/SettingsSection", () => ({
  SettingsSection: ({ children }: { children: ReactNode }) => <section>{children}</section>,
}));
vi.mock("../../i18n/safeGT", async () => {
  const { gtStub } = await import("../../features/terminal/rnDomTestDoubles.test-support");
  return { useSafeGT: () => gtStub };
});
function studioSession() {
  return new FleetInterestSession("studio", "studio", { openMachine: vi.fn(), setMachineInterest: vi.fn() });
}

it("keeps the default machine row and resolves the relay's next Hub after a discarded upgrade", async () => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  data.primary = "studio";
  const relay = studioSession();
  relay.update([], "studio");
  relay.updateExecutionSettings({ defaultExecutionMachine: "last", canWrite: true });
  const container = document.createElement("div");
  const root = createRoot(container);
  function Target() {
    const host = useExecutionMachine();
    return <output>{host.environmentId ?? host.resolution.kind}</output>;
  }
  try {
    await act(() => root.render(<><Target /><HostExecutionMachineSetting /></>));
    expect(container.textContent).toContain("Last used");
    await act(() => {
      const candidate = new FleetInterestSession("studio", "studio", {
        openMachine: vi.fn(), setMachineInterest: vi.fn(),
      }, "candidate");
      candidate.update([], null);
      candidate.updateExecutionSettings({ defaultExecutionMachine: "studio", canWrite: false });
      candidate.close();
    });
    expect(container.textContent).toContain("Last used");
    await act(() => {
      relay.updateExecutionSettings({ defaultExecutionMachine: "hub", canWrite: true });
      relay.update([], "lab");
    });
    expect(container.querySelector("output")?.textContent).toBe("lab");
    expect(container.textContent).toContain("Default machine");
    expect(container.textContent).toContain("Hub · lab");
  } finally {
    await act(() => root.unmount());
    relay.close();
  }
});

it("targets only the primary host and waits for destination readback, including after a switch", async () => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  const session = studioSession();
  session.update([], "lab");
  const root = createRoot(document.createElement("div"));
  let current!: ReturnType<typeof useExecutionMachine>;
  function Probe() {
    current = useExecutionMachine();
    return null;
  }
  const response = (setting?: string) =>
    AsyncResult.success({ ok: true, canWrite: true, defaultExecutionMachine: setting });
  data.call.mockResolvedValueOnce(response("hub"));
  await act(() => root.render(<Probe />));
  expect(current.environmentId).toBe("lab");
  expect(data.call).toHaveBeenCalledExactlyOnceWith({
    environmentId: "studio",
    input: { method: GOAT2_NOTIFICATIONS_METHODS.get },
  });
  data.call.mockResolvedValueOnce(response());
  expect(await current.save("last")).toBe(false);
  expect(current.environmentId).toBe("lab");
  data.call.mockResolvedValueOnce(response("last"));
  await act(async () => {
    expect(await current.save("last")).toBe(true);
  });
  expect(current.environmentId).toBe("studio");
  expect(data.call).toHaveBeenLastCalledWith({
    environmentId: "studio",
    input: {
      method: GOAT2_NOTIFICATIONS_METHODS.update,
      payload: { defaultExecutionMachine: "last" },
    },
  });
  let lab!: FleetInterestSession;
  await act(() => {
    lab = new FleetInterestSession("lab", "lab", { openMachine: vi.fn(), setMachineInterest: vi.fn() });
  });
  const pending = Promise.withResolvers<ReturnType<typeof response>>();
  data.primary = "lab";
  data.call.mockReturnValueOnce(pending.promise);
  await act(() => root.render(<Probe />));
  expect(current.resolution.kind).toBe("pending");
  await act(async () => pending.resolve(response()));
  expect(current.environmentId).toBe("lab");
  expect(await current.save("hub")).toBe(false);
  expect(data.call).toHaveBeenCalledTimes(4);
  await act(() => root.unmount());
  session.close();
  lab.close();
});

it("blocks automatic routing on a settings read issue even when the returned default is last", async () => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  data.primary = "studio";
  const session = studioSession();
  data.call.mockResolvedValueOnce(AsyncResult.success({
    ok: true, defaultExecutionMachine: "last", executionMachineReadFailed: true, canWrite: true,
  }));
  function Probe() {
    const host = useExecutionMachine();
    return host.failed && !host.environmentId ? "blocked" : host.resolution.kind;
  }
  const container = document.createElement("div");
  const view = createRoot(container);
  try {
    await act(() => view.render(<Probe />));
    expect(container.textContent).toBe("blocked");
  } finally {
    await act(() => view.unmount());
    session.close();
  }
});

it("keeps the mounted roster current and waits for both new socket frames on reconnect", async () => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  data.primary = "studio";
  data.call.mockResolvedValueOnce(AsyncResult.success({ ok: true, defaultExecutionMachine: "last" }));
  const first = studioSession();
  first.update([], "lab");
  const container = document.createElement("div");
  const root = createRoot(container);
  let isCurrent!: () => boolean;
  function RosterTarget() {
    const host = useExecutionMachine();
    isCurrent = host.isCurrent;
    return host.environmentId ?? host.resolution.kind;
  }
  let next!: FleetInterestSession;
  try {
    await act(() => root.render(<RosterTarget />));
    expect(container.textContent).toBe("studio");
    const atTap = isCurrent;
    expect(atTap()).toBe(true);
    await act(() => first.updateExecutionSettings({ defaultExecutionMachine: "hub", canWrite: true }));
    expect(atTap()).toBe(false);
    expect(container.textContent).toBe("lab");
    const pending = Promise.withResolvers<unknown>();
    data.call.mockReturnValueOnce(pending.promise);
    await act(() => { next = studioSession(); });
    expect(container.textContent).toBe("pending");
    await act(() => first.updateExecutionSettings({ defaultExecutionMachine: "studio", canWrite: true }));
    await act(() => next.updateExecutionSettings({ defaultExecutionMachine: "hub", canWrite: true }));
    expect(container.textContent).toBe("pending");
    await act(() => next.update([], "studio"));
    expect(container.textContent).toBe("studio");
    await act(() => pending.resolve(AsyncResult.success({ ok: true, defaultExecutionMachine: "lab" })));
    expect(container.textContent).toBe("studio");
    // The connection presentation can lag behind the socket teardown.
    data.call.mockResolvedValue(AsyncResult.success({ ok: true, defaultExecutionMachine: "studio" }));
    await act(async () => next.close());
    expect(container.textContent).toBe("pending");
  } finally {
    await act(() => root.unmount());
    first.close();
    next?.close();
  }
});
