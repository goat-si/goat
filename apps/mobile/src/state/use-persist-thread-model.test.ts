// @vitest-environment jsdom
import {
  EnvironmentId,
  ProviderInstanceId,
  ThreadId,
  type ModelSelection,
} from "@goat2/contracts";
import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";

const harness = vi.hoisted(() => ({
  setModel: vi.fn(async (..._args: unknown[]) => ({ _tag: "Success" as string })),
  hasOperateScope: true,
  alert: vi.fn(),
}));

vi.mock("../components/ui/Dialog", () => ({ alert: harness.alert }));
vi.mock("./session", () => ({ readEnvironmentScope: () => harness.hasOperateScope }));
vi.mock("./threads", () => ({ threadEnvironment: { setModelSelection: "setModelSelection" } }));
vi.mock("./use-atom-command", () => ({ useAtomCommand: () => harness.setModel }));

import { usePersistThreadModel } from "./use-persist-thread-model";

const thread = {
  environmentId: EnvironmentId.make("env-1"),
  id: ThreadId.make("thread-1"),
  modelSelection: {
    instanceId: ProviderInstanceId.make("codex"),
    model: "gpt-6.1-sol",
  },
} as unknown as EnvironmentThreadShell;

async function renderPersist(): Promise<ReturnType<typeof usePersistThreadModel>> {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const observed: { persist: ReturnType<typeof usePersistThreadModel> | null } = { persist: null };
  function Probe() {
    observed.persist = usePersistThreadModel();
    return null;
  }
  const root = createRoot(document.createElement("div"));
  await act(async () => root.render(createElement(Probe)));
  await act(async () => root.unmount());
  if (observed.persist === null) throw new Error("usePersistThreadModel did not render.");
  return observed.persist;
}

describe("usePersistThreadModel", () => {
  it("persists cross-provider model switches on normal threads when allowed", async () => {
    harness.hasOperateScope = true;
    harness.setModel.mockClear();
    harness.alert.mockClear();

    const persist = await renderPersist();
    const claude: ModelSelection = {
      instanceId: ProviderInstanceId.make("claudeAgent"),
      model: "claude-opus-5-5",
    };

    await act(async () => persist(thread, claude, { allowProviderSwitch: true }));
    expect(harness.setModel).toHaveBeenCalledWith({
      environmentId: thread.environmentId,
      input: { threadId: thread.id, modelSelection: claude },
    });
  });

  it("blocks cross-provider switching only when explicitly locked (allowProviderSwitch: false)", async () => {
    harness.hasOperateScope = true;
    harness.setModel.mockClear();

    const persist = await renderPersist();
    const claude: ModelSelection = {
      instanceId: ProviderInstanceId.make("claudeAgent"),
      model: "claude-opus-5-5",
    };

    await act(async () => persist(thread, claude, { allowProviderSwitch: false }));
    expect(harness.setModel).not.toHaveBeenCalled();

    // Same-provider switch still persists when locked.
    const sameProvider: ModelSelection = {
      instanceId: ProviderInstanceId.make("codex"),
      model: "gpt-6.1-luna",
    };
    await act(async () => persist(thread, sameProvider, { allowProviderSwitch: false }));
    expect(harness.setModel).toHaveBeenCalledOnce();
  });
});
