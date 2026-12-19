// @vitest-environment jsdom
import { act, type ReactElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { DefaultWriteTierControl, ToolApprovalTierPicker } from "./ToolApprovalTierPicker.tsx";

const store = vi.hoisted(() => ({
  setConnectorToolTier: vi.fn(),
  setConnectorDefaultWriteTier: vi.fn(),
  revokeBotReadOnlyAllow: vi.fn(),
}));

vi.mock("./connectorsStore.ts", () => store);

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;

function mount(node: ReactElement) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  act(() => root.render(node));
  cleanup = () => {
    act(() => root.unmount());
    container.remove();
  };
  return container;
}

const tools = [
  { toolName: "list_messages", actionClass: "read_only" as const },
  { toolName: "create_draft", actionClass: "write" as const },
  { toolName: "send_message", actionClass: "external_send" as const },
];

function picker() {
  return (
    <ToolApprovalTierPicker
      connectorId="gmail"
      remoteMachineId={null}
      tools={tools}
      tiers={[
        {
          connectorId: "gmail",
          toolName: "create_draft",
          tier: "needs_approval",
          updatedAtMs: 1,
        },
      ]}
      defaultWriteTier={undefined}
      botReadOnlyAllows={[
        { botId: "bot-1", connectorId: "gmail", accountId: "work", toolName: "list_messages" },
      ]}
      disabled={false}
    />
  );
}

describe("ToolApprovalTierPicker", () => {
  afterEach(() => {
    cleanup?.();
    cleanup = null;
    vi.clearAllMocks();
  });

  it("summarizes tools and sends the selected tier, while write tools cannot always allow", async () => {
    store.setConnectorToolTier.mockResolvedValue({ ok: true });
    const el = mount(picker());
    expect(el.textContent).toContain("3 tools · 2 ask first");
    const toggle = el.querySelector<HTMLButtonElement>("[data-tool-approvals-toggle='gmail']");
    act(() => toggle?.click());
    const write = el.querySelector("[data-tool-approval-tool='create_draft']");
    expect(write?.querySelector<HTMLButtonElement>("[data-tool-tier='always_allow']")?.disabled).toBe(true);
    expect(write?.textContent).toContain("Read-only tools only");
    const read = el.querySelector("[data-tool-approval-tool='list_messages']");
    const always = read?.querySelector<HTMLButtonElement>("[data-tool-tier='always_allow']");
    expect(always?.disabled).toBe(false);
    await act(async () => {
      always?.click();
      await Promise.resolve();
    });
    expect(store.setConnectorToolTier).toHaveBeenCalledWith(null, {
      connectorId: "gmail",
      toolName: "list_messages",
      tier: "always_allow",
    });
  });

  it("shows the host's forbidden-choice message inline", async () => {
    store.setConnectorToolTier.mockResolvedValue({
      ok: false,
      code: "always_allow_read_only",
      message: "Always allow is only for a host-verified read-only tool.",
    });
    const el = mount(picker());
    act(() => el.querySelector<HTMLButtonElement>("[data-tool-approvals-toggle='gmail']")?.click());
    const ask = el.querySelector<HTMLButtonElement>(
      "[data-tool-approval-tool='send_message'] [data-tool-tier='needs_approval']",
    );
    await act(async () => {
      ask?.click();
      await Promise.resolve();
    });
    expect(el.querySelector("[role='alert']")?.textContent).toContain(
      "host-verified read-only tool",
    );
  });

  it("revokes the exact per-bot allow and clears a stored tool tier", async () => {
    store.revokeBotReadOnlyAllow.mockResolvedValue({ ok: true });
    store.setConnectorToolTier.mockResolvedValue({ ok: true });
    const el = mount(picker());
    act(() => el.querySelector<HTMLButtonElement>("[data-tool-approvals-toggle='gmail']")?.click());
    const remove = Array.from(el.querySelectorAll("button")).find((button) => button.textContent === "Remove");
    await act(async () => {
      remove?.click();
      await Promise.resolve();
    });
    expect(store.revokeBotReadOnlyAllow).toHaveBeenCalledWith(null, {
      botId: "bot-1",
      connectorId: "gmail",
      accountId: "work",
      toolName: "list_messages",
    });
    const reset = Array.from(el.querySelectorAll("button")).find(
      (button) => button.textContent === "Use current rules",
    );
    await act(async () => {
      reset?.click();
      await Promise.resolve();
    });
    expect(store.setConnectorToolTier).toHaveBeenLastCalledWith(null, {
      connectorId: "gmail",
      toolName: "create_draft",
      tier: null,
    });
  });

  it("sets the default write tier", async () => {
    store.setConnectorDefaultWriteTier.mockResolvedValue({ ok: true });
    const el = mount(<DefaultWriteTierControl remoteMachineId={null} value={undefined} disabled={false} />);
    const select = el.querySelector<HTMLSelectElement>("select");
    if (!select) throw new Error("missing default write tier select");
    await act(async () => {
      select.value = "needs_approval";
      select.dispatchEvent(new Event("change", { bubbles: true }));
      await Promise.resolve();
    });
    expect(store.setConnectorDefaultWriteTier).toHaveBeenCalledWith(null, "needs_approval");
  });

  it("clears the default write tier back to the current rules", async () => {
    store.setConnectorDefaultWriteTier.mockResolvedValue({ ok: true });
    const el = mount(
      <DefaultWriteTierControl remoteMachineId={null} value="needs_approval" disabled={false} />,
    );
    const select = el.querySelector<HTMLSelectElement>("select");
    if (!select) throw new Error("missing default write tier select");
    await act(async () => {
      select.value = "default";
      select.dispatchEvent(new Event("change", { bubbles: true }));
      await Promise.resolve();
    });
    expect(store.setConnectorDefaultWriteTier).toHaveBeenCalledWith(null, null);
  });
});
