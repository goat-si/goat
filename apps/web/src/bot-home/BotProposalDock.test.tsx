// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { installTimelineDomShims } from "./botChatTestHarness.tsx";
import { BotProposalDock } from "./BotProposalDock.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const proposal = { proposalId: "p1", name: "Standup", face: { shape: "squircle", color: "blue", goat: false }, purpose: "Daily updates", instructions: "Send summaries to the team", reason: "Keep everyone informed", expiresAt: "2099-01-01T00:00:00Z", status: "pending" };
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


it("lets a person inspect instructions before accepting", () => {
  render(true);
  const disclosure = host.querySelector("details");
  expect(disclosure?.querySelector("summary")?.textContent).toBe("Instructions");
  expect(disclosure?.textContent).toContain("Send summaries to the team");
});

it.each([["Accept", "Accepted"], ["Dismiss", "Dismissed"]] as const)("announces %s and keeps focus after the card disappears", async (action, outcome) => {
  document.body.appendChild(host);
  const resolve = render(true);
  const button = [...host.querySelectorAll("button")].find((b) => b.textContent === action)!;
  button.focus();
  await act(async () => { button.click(); });
  render(true, action === "Accept" ? "accepted" : "dismissed", resolve);
  const announcement = host.querySelector('[aria-live="polite"]');
  expect(announcement?.textContent).toContain(outcome);
  expect(document.activeElement).toBe(announcement);
  host.remove();
});

it("reloads after a local cards reset without resurrecting a settled proposal", async () => {
  const { connectedClient, makeBotCard, mountWithHost } = await import("./botChatTestHarness.tsx");
  const { ConnectedBotProposalDock } = await import("./BotProposalDock.tsx");
  const { transport, client } = connectedClient(makeBotCard("bot-thread"));
  const mounted = mountWithHost(client, <ConnectedBotProposalDock locale="en" />);
  const status = transport.sent.find((f) => f.type === "subscribe_host_status")!;
  await act(async () => { transport.emit({ type: "host_status", subId: status.subId, botProposals: true } as never); });
  const first = transport.sent.find((f) => f.type === "list_bot_proposals")!;
  await act(async () => { transport.emit({ type: "command_result", reqId: first.reqId, ok: true, value: { botProposals: [proposal] } } as never); });
  const cards = transport.sent.find((f) => f.type === "subscribe_cards")!;
  await act(async () => { transport.emit({ type: "bot_proposal_changed", subId: cards.subId, proposal: { ...proposal, status: "accepted" } } as never); });
  expect(mounted.host.textContent).not.toContain("Standup");
  await act(async () => { transport.emit({ type: "cards_reset", subId: cards.subId } as never); });
  expect(mounted.host.textContent).not.toContain("Standup");
  const requests = transport.sent.filter((f) => f.type === "list_bot_proposals");
  expect(requests).toHaveLength(2);
  await act(async () => { transport.emit({ type: "command_result", reqId: requests[1]!.reqId, ok: true, value: { botProposals: [{ ...proposal, proposalId: "p2", name: "New bot" }] } } as never); });
  expect(mounted.host.textContent).not.toContain("Standup");
  expect(mounted.host.textContent).toContain("New bot");
  mounted.unmount(); client.close();
});
