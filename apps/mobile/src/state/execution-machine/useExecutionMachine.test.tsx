// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { AsyncResult } from "effect/reactivity";
import { expect, it, vi } from "vite-plus/test";
import { GOAT2_NOTIFICATIONS_METHODS } from "@goat2/client/notifications";
import { useExecutionMachine } from "./useExecutionMachine";

const data = vi.hoisted(() => ({
  primary: "studio",
  call: vi.fn(),
  snapshots: [{ environmentId: "studio", localNodeId: "studio", homeNodeId: "lab", machines: [] }],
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
vi.mock("@goat2/client/fleet-interest", () => ({
  subscribeMobileFleetSnapshots: () => () => {},
  getMobileFleetSnapshots: () => data.snapshots,
}));
vi.mock("../../persistence/hot-shell-store", () => ({
  defaultHotShellKvStore: { getStringSync: () => null },
}));
it("targets only the primary host and waits for destination readback, including after a switch", async () => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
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
});
