// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { installTimelineDomShims } from "./botChatTestHarness.tsx";
import { BotProposalDock } from "./BotProposalDock.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const proposal = { proposalId: "p1", name: "Standup", face: { shape: "squircle", color: "blue", goat: false }, purpose: "Daily updates", reason: "Keep everyone informed", expiresAt: "2099-01-01T00:00:00Z", status: "pending" };
installTimelineDomShims();
const host = document.createElement("div");
const root = createRoot(host);
afterEach(() => { act(() => root.render(null)); });
function render(supported: boolean, status = "pending", resolve = vi.fn(async () => ({ ok: true }))) {
  act(() => root.render(<BotProposalDock supported={supported} proposals={[{ ...proposal, status }]} resolve={resolve} locale="en" />));
  return resolve;
}
it("hides without capability and displays a pending proposal with its face", () => {
  render(false); expect(host.textContent).not.toContain("Standup");
  render(true); expect(host.textContent).toContain("Standup"); expect(host.textContent).toContain("Daily updates"); expect(host.textContent).toContain("Keep everyone informed"); expect(host.querySelector('[data-proposal-face]')).not.toBeNull();
});
it.each([["Accept", true, "accepted"], ["Dismiss", false, "dismissed"]] as const)("%s resolves and disappears on host update", async (label, accept, status) => {
  const resolve = render(true);
  await act(async () => { [...host.querySelectorAll("button")].find((b) => b.textContent === label)!.click(); });
  expect(resolve).toHaveBeenCalledWith("p1", accept);
  render(true, status, resolve); expect(host.textContent).not.toContain("Standup");
});
it("removes expired proposals", () => { render(true, "expired"); expect(host.textContent).not.toContain("Standup"); });
it("shows a refusal", async () => {
  render(true, "pending", vi.fn(async () => ({ ok: false, error: { message: "Not permitted" } })) as never);
  await act(async () => { [...host.querySelectorAll("button")].find((b) => b.textContent === "Accept")!.click(); });
  expect(host.textContent).toContain("Not permitted");
});

it("loads from the supported host and follows card subscription events", async () => {
  const { connectedClient, makeBotCard, mountWithHost } = await import("./botChatTestHarness.tsx");
  const { ConnectedBotProposalDock } = await import("./BotProposalDock.tsx");
  const { transport, client } = connectedClient(makeBotCard("bot-thread"));
  const mounted = mountWithHost(client, <ConnectedBotProposalDock locale="en" />);
  const status = transport.sent.find((f) => f.type === "subscribe_host_status");
  expect(status?.type).toBe("subscribe_host_status");
  await act(async () => { transport.emit({ type: "host_status", subId: status!.subId, botProposals: true } as never); });
  const list = transport.sent.find((f) => f.type === "list_bot_proposals");
  expect(list?.type).toBe("list_bot_proposals");
  await act(async () => { transport.emit({ type: "command_result", reqId: list!.reqId, ok: true, value: { botProposals: [proposal] } } as never); });
  expect(mounted.host.textContent).toContain("Standup");
  await act(async () => { [...mounted.host.querySelectorAll("button")].find((b) => b.textContent === "Accept")!.click(); });
  const resolution = transport.sent.find((f) => f.type === "resolve_bot_proposal");
  expect(resolution).toMatchObject({ proposalId: "p1", accept: true });
  await act(async () => { transport.emit({ type: "command_result", reqId: resolution!.reqId, ok: true } as never); });
  const cardSub = transport.sent.find((f) => f.type === "subscribe_cards");
  await act(async () => { transport.emit({ type: "bot_proposal_changed", subId: cardSub!.subId, proposal: { ...proposal, status: "expired" } } as never); });
  expect(mounted.host.textContent).not.toContain("Standup");
  mounted.unmount(); client.close();
});
