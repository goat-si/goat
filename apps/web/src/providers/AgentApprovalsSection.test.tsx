// @vitest-environment jsdom
// Settings > Security & System > Agent approvals: the silent empty state, task approvals with their end and Revoke, receipts per
// machine with Undo, and the live page over the connectors routes and /api/control/approvals.
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ConnectorsSnapshot, ControlApprovalsSnapshot, ControlLeaseView, ControlReceiptView, ThreadId } from "@goat2/contracts-rs";
import "../i18n/groups/settings.ts";
import { setGoat2InboxSource } from "../inbox/source.ts";
import { AgentApprovalsMain, AgentApprovalsSection } from "./AgentApprovalsSection.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const NOW = Date.parse("2026-12-29T03:00:00.000Z");
const THREAD = "thr_1" as ThreadId;

const lease = (over: Partial<ControlLeaseView> = {}): ControlLeaseView => ({
  leaseId: "lease-1",
  planHash: "sha256:4f1c",
  threadId: THREAD,
  targetNodes: ["Mac mini", "Studio"],
  riskClass: "R3",
  expiresAtMs: NOW + 90_000,
  signedDisplayFields: [{ label: "Setting", value: "autoUpdate = on" }],
  ...over,
});
const receipt = (over: Partial<ControlReceiptView> = {}): ControlReceiptView => ({
  receiptId: "rcpt-1",
  threadId: THREAD,
  targetNodes: ["Mac mini"],
  decidedAtMs: NOW - 60_000,
  status: "accepted",
  signedDisplayFields: [{ label: "Setting", value: "autoUpdate = on" }],
  undo: "available",
  ...over,
});

const mounted: Array<() => Promise<void>> = [];
async function mount(node: ReactNode) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  const render = (next: ReactNode) => act(async () => { root.render(next); });
  await render(node);
  mounted.push(async () => { await act(async () => { root.unmount(); }); container.remove(); });
  const get = <E extends Element = HTMLElement>(selector: string) => container.querySelector<E>(selector);
  const click = (selector: string) => act(async () => { get<HTMLButtonElement>(selector)!.click(); });
  return { container, render, get, click };
}

beforeEach(() => { vi.useFakeTimers({ now: NOW }); });
afterEach(async () => {
  for (const end of mounted.splice(0)) await end();
  setGoat2InboxSource(null);
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

describe("AgentApprovalsSection", () => {
  it("without any approval shows one quiet line and no control", async () => {
    const { container, get } = await mount(<AgentApprovalsSection />);
    expect(get("[data-approvals-empty]")?.textContent).toContain("No active approvals");
    expect(container.querySelectorAll("button")).toHaveLength(0);
    for (const part of ["leases", "standing", "receipts", "waiting", "error", "loading"]) {
      expect(get("[data-approvals-" + part + "]"), part).toBeNull();
    }
  });

  it("does not say that nothing is active while the answer is missing", async () => {
    const onRetry = vi.fn();
    const { render, get, click } = await mount(<AgentApprovalsSection status="loading" />);
    expect(get("[data-approvals-loading]")).not.toBeNull();
    expect(get("[data-approvals-empty]")).toBeNull();
    await render(<AgentApprovalsSection status="error" onRetry={onRetry} />);
    expect(get("[data-approvals-empty]")).toBeNull();
    await click("[data-approvals-error] button");
    expect(onRetry).toHaveBeenCalledOnce();
  });

  it("lists a task approval with its machines, risk, time left and ids", async () => {
    const { get } = await mount(<AgentApprovalsSection activeLeases={[lease()]} />);
    const row = get('[data-approval-lease="lease-1"]')!;
    expect(row.textContent).toContain("Mac mini, Studio");
    expect(row.querySelector("[data-approval-risk]")?.getAttribute("data-approval-risk")).toBe("R3");
    expect(row.querySelector("[data-approval-risk]")?.textContent).toBe("R3 · High risk");
    expect(row.querySelector("[data-approval-time-left]")?.textContent).toBe("1m 30s left");
    const details = row.querySelector("details")!;
    expect(details.open).toBe(false);
    expect(details.textContent).toContain("lease-1");
    expect(details.textContent).toContain("sha256:4f1c");
    // A host that cannot revoke gets no dead button.
    expect(row.querySelector("button")).toBeNull();
  });

  it("counts down and drops the approval when it ends", async () => {
    const long = lease({ leaseId: "lease-2", expiresAtMs: NOW + 2 * 3_600_000 });
    const { get } = await mount(<AgentApprovalsSection activeLeases={[lease(), long]} />);
    await act(async () => { vi.advanceTimersByTime(60_000); });
    expect(get('[data-approval-lease="lease-1"] [data-approval-time-left]')?.textContent).toBe("30s left");
    expect(get('[data-approval-lease="lease-2"] [data-approval-time-left]')?.textContent).toBe("1h 59m left");
    await act(async () => { vi.advanceTimersByTime(30_000); });
    expect(get('[data-approval-lease="lease-1"]')).toBeNull();
    expect(get('[data-approval-lease="lease-2"]')).not.toBeNull();
  });

  it("revokes on the first click, once, and says when it may still be active", async () => {
    let fail = () => {};
    const onRevokeLease = vi.fn(() => new Promise<void>((_resolve, reject) => { fail = () => reject(new Error("offline")); }));
    const { get, click } = await mount(<AgentApprovalsSection activeLeases={[lease()]} onRevokeLease={onRevokeLease} />);
    const button = '[data-approval-revoke="lease-1"]';
    expect(get(button)?.getAttribute("aria-label")).toBe("Revoke approval: Mac mini, Studio");
    await click(button);
    expect(onRevokeLease).toHaveBeenCalledExactlyOnceWith("lease-1");
    expect(get<HTMLButtonElement>(button)!.disabled).toBe(true);
    await click(button);
    expect(onRevokeLease).toHaveBeenCalledOnce();
    await act(async () => { fail(); });
    expect(get('[data-approval-lease="lease-1"] [role="alert"]')?.textContent).toContain("may still be active");
    expect(get<HTMLButtonElement>(button)!.disabled).toBe(false);
  });

  it("lists receipts per machine, newest first, and offers Undo only where it can work", async () => {
    const onUndoReceipt = vi.fn();
    const { undo: _undo, ...final } = receipt({ receiptId: "final", decidedAtMs: NOW - 120_000 });
    const receipts = [
      receipt({ receiptId: "old", targetNodes: ["Studio"], decidedAtMs: NOW - 9_000_000, undo: "undone" }),
      receipt(),
      receipt({ receiptId: "no", targetNodes: ["Laptop"], status: "rejected" }),
      receipt({ receiptId: "lost", targetNodes: ["Server"], status: "unknown_outcome" }),
      final,
    ];
    const { container, render, get, click } = await mount(<AgentApprovalsSection receipts={receipts} onUndoReceipt={onUndoReceipt} />);
    const ids = [...container.querySelectorAll("[data-approval-receipt]")].map((row) => row.getAttribute("data-approval-receipt"));
    expect(ids).toEqual(["rcpt-1", "no", "lost", "final", "old"]);
    expect([...container.querySelectorAll("[data-approval-undo]")].map((b) => b.getAttribute("data-approval-undo"))).toEqual(["rcpt-1"]);
    const label = (id: string) => get('[data-approval-receipt="' + id + '"] [data-approval-status]')?.textContent;
    expect([label("rcpt-1"), label("no"), label("lost"), label("old")]).toEqual(["Accepted", "Rejected", "Outcome unknown", "Undone"]);
    expect(get('[data-approval-receipt="lost"]')?.textContent).toContain("Server did not confirm the result");
    expect(get('[data-approval-receipt="rcpt-1"] time')?.getAttribute("datetime")).toBe("2026-12-29T02:59:00.000Z");
    await click('[data-approval-undo="rcpt-1"]');
    // It worked, but the list still has the old receipt: the button waits for the new one and cannot fire again.
    expect(get('[data-approval-undo="rcpt-1"]')?.textContent).toBe("Undoing…");
    await click('[data-approval-undo="rcpt-1"]');
    expect(onUndoReceipt).toHaveBeenCalledExactlyOnceWith("rcpt-1");
    await render(<AgentApprovalsSection receipts={[receipt({ undo: "undone" })]} onUndoReceipt={onUndoReceipt} />);
    expect(label("rcpt-1")).toBe("Undone");
    expect(get('[data-approval-undo="rcpt-1"]')).toBeNull();
  });

  it("keeps a long history behind one button", async () => {
    const receipts = Array.from({ length: 8 }, (_, i) => receipt({ receiptId: "r" + i, decidedAtMs: NOW - i }));
    const { container, get, click } = await mount(<AgentApprovalsSection receipts={receipts} />);
    expect(container.querySelectorAll("[data-approval-receipt]")).toHaveLength(5);
    await click("[data-approvals-show-all]");
    expect(container.querySelectorAll("[data-approval-receipt]")).toHaveLength(8);
    expect(get("[data-approvals-show-all]")).toBeNull();
  });

  it("names every machine of a run, and offers Undo for the part that was done", async () => {
    const partial = receipt({ status: "partial", targetNodes: ["Mac mini", "Studio"] });
    const onUndoReceipt = vi.fn(() => Promise.reject(new Error("partially_undone")));
    const { render, get, click } = await mount(<AgentApprovalsSection receipts={[partial]} onUndoReceipt={onUndoReceipt} />);
    expect(get("[data-approval-status]")?.textContent).toBe("Partly done");
    expect(get("[data-approval-undo]")?.getAttribute("aria-label")).toBe("Undo on Mac mini, Studio");
    await click("[data-approval-undo]");
    expect(get('[role="alert"]')?.textContent).toContain("could not be undone. Check Mac mini, Studio");
    // The host took a part of it back, so the row says that and offers nothing more.
    await render(<AgentApprovalsSection receipts={[{ ...partial, undo: "undone" }]} onUndoReceipt={onUndoReceipt} />);
    expect(get('[role="alert"]')?.textContent).toContain("Some changes were undone");
    expect(get("[data-approval-undo]")).toBeNull();
  });
});

describe("AgentApprovalsMain", () => {
  const grant = { grantId: "g1", accountId: "me@example.com", connectorId: "gmail", action: "send_email", recipientOrTarget: "team@example.com", createdAtMs: NOW };
  const other = { ...grant, grantId: "g2", recipientOrTarget: "boss@example.com" };

  const botAllow = { botId: "bot-1", connectorId: "gmail", accountId: "me@example.com", toolName: "search_mail" };

  const noTasks: ControlApprovalsSnapshot = { serverNowMs: NOW, leases: [], receipts: [] };

  function stubHost(revokeStatus = 200, first: { readonly grants?: ReadonlyArray<typeof grant>; readonly botAllows?: ReadonlyArray<typeof botAllow> } = {}) {
    let grants = first.grants ?? [grant, other];
    let botAllows = first.botAllows;
    const calls: Array<{ readonly url: string; readonly body: unknown }> = [];
    vi.stubGlobal("fetch", vi.fn(async (input: string, init?: RequestInit) => {
      const url = String(input);
      calls.push({ url, body: init?.body ? JSON.parse(String(init.body)) : null });
      if (url.endsWith("/api/control/approvals")) return new Response(JSON.stringify(noTasks));
      if (url.includes("/bot-readonly-allows/revoke")) {
        botAllows = [];
        return new Response("{}");
      }
      if (url.includes("/standing-grants/revoke")) {
        if (revokeStatus !== 200) return new Response(JSON.stringify({ code: "unavailable" }), { status: revokeStatus });
        const { grantId } = JSON.parse(String(init?.body)) as { grantId: string };
        grants = grants.filter((g) => g.grantId !== grantId);
        return new Response("{}");
      }
      const snapshot = { connectors: [{ id: "gmail", displayName: "Gmail" }], standingGrants: grants, botReadOnlyAllows: botAllows } as unknown as ConnectorsSnapshot;
      return new Response(JSON.stringify(snapshot));
    }));
    return calls;
  }
  const settle = () => act(async () => { await vi.advanceTimersByTimeAsync(0); });

  it("shows the host's always-allowed actions and revokes one there", async () => {
    const calls = stubHost();
    const { container, get, click } = await mount(<AgentApprovalsMain remoteMachineId={null} />);
    await settle();
    expect(get('[data-approval-standing="g1"]')?.textContent).toContain("Gmail");
    expect(get('[data-approval-standing="g1"]')?.textContent).toContain("send_email → team@example.com");
    // Nothing is made up for what this host has none of.
    expect(get("[data-approvals-leases]")).toBeNull();
    expect(get("[data-approvals-receipts]")).toBeNull();
    await click('[data-approval-revoke="g1"]');
    await settle();
    expect(calls.find((c) => c.url.endsWith("/api/connectors/standing-grants/revoke"))?.body).toEqual({ grantId: "g1" });
    expect([...container.querySelectorAll("[data-approval-standing]")].map((r) => r.getAttribute("data-approval-standing"))).toEqual(["g2"]);
  });

  it("lists what one bot may always do, and revokes exactly that", async () => {
    const calls = stubHost(200, { grants: [], botAllows: [botAllow] });
    const { get, click } = await mount(<AgentApprovalsMain remoteMachineId={null} bots={[{ id: "bot-1", name: "Reviewer" }]} />);
    await settle();
    expect(get("[data-approvals-empty]")).toBeNull();
    expect(get("[data-approval-standing]")?.textContent).toContain("Gmailsearch_mailme@example.com · Only for Reviewer");
    await click("[data-approval-revoke]");
    await settle();
    expect(calls.find((c) => c.url.endsWith("/api/connectors/bot-readonly-allows/revoke"))?.body).toEqual(botAllow);
    expect(get("[data-approvals-empty]")?.textContent).toContain("Rules for single tools are in Skills & MCP");
  });

  it("keeps the row and says so when the host refuses the revoke", async () => {
    stubHost(503);
    const { get, click } = await mount(<AgentApprovalsMain remoteMachineId={null} />);
    await settle();
    await click('[data-approval-revoke="g1"]');
    await settle();
    expect(get('[data-approval-standing="g1"] [role="alert"]')?.textContent).toContain("may still be active");
    expect(get('[data-approval-standing="g2"] [role="alert"]')).toBeNull();
  });

  it("reads another machine's list without a Revoke button", async () => {
    const calls = stubHost();
    const { get } = await mount(<AgentApprovalsMain remoteMachineId="node-b" />);
    await settle();
    expect(calls[0]?.url).toContain("?machine=node-b");
    expect(get("[data-approvals-standing]")?.textContent).toContain("Open Settings on that machine");
    expect(get("[data-approval-revoke]")).toBeNull();
    // That machine's task approvals are not read from here, and the page says so.
    expect(calls.some((c) => c.url.includes("/api/control/"))).toBe(false);
    expect(get("[data-approvals-tasks-note]")?.textContent).toContain("only in GOAT on the computer where they were approved");
  });

  function stubTasks(answer: (action: string | null, body: Record<string, string> | null) => Response) {
    const calls: Array<{ readonly action: string | null; readonly init: RequestInit | undefined }> = [];
    vi.stubGlobal("fetch", vi.fn(async (input: string, init?: RequestInit) => {
      const url = String(input);
      if (!url.includes("/api/control/approvals")) return new Response(JSON.stringify({ connectors: [], standingGrants: [] }));
      const action = url.split("/api/control/approvals")[1]?.slice(1) || null;
      calls.push({ action, init });
      return answer(action, init?.body ? JSON.parse(String(init.body)) : null);
    }));
    return calls;
  }
  const json = (value: unknown, status = 200) => new Response(JSON.stringify(value), { status });

  it("shows the live leases by this device's clock and revokes one on the host", async () => {
    let leases = [lease({ riskClass: "R2" })];
    // The host's clock is an hour behind.
    const calls = stubTasks((action, body) => {
      if (action === "revoke") leases = leases.filter((l) => l.leaseId !== body?.leaseId);
      return json(action === "revoke" ? { ok: true } : {
        serverNowMs: Date.now() - 3_600_000,
        leases: leases.map((l) => ({ ...l, expiresAtMs: l.expiresAtMs - 3_600_000 })),
        receipts: [],
      });
    });
    const { get, click } = await mount(<AgentApprovalsMain remoteMachineId={null} />);
    await settle();
    expect(get("[data-approval-time-left]")?.textContent).toBe("1m 30s left");
    expect(calls[0]?.init?.cache).toBe("no-store");
    await click('[data-approval-revoke="lease-1"]');
    await settle();
    expect(calls.map((c) => c.action)).toEqual([null, "revoke", null]);
    expect(calls[1]?.init?.body).toBe(JSON.stringify({ leaseId: "lease-1" }));
    expect(get("[data-approvals-leases]")).toBeNull();
    expect(get("[data-approvals-empty]")).not.toBeNull();
  });

  it("undoes a run with one click and shows the host's new list", async () => {
    let undone = false;
    const calls = stubTasks((action) => {
      if (action === "undo") undone = true;
      const back = receipt({ receiptId: "rcpt-2", decidedAtMs: NOW, undo: "available" });
      const receipts = undone ? [back, receipt({ undo: "undone" })] : [receipt()];
      return json(action === "undo" ? { ok: true } : { serverNowMs: Date.now(), leases: [], receipts });
    });
    const { container, get, click } = await mount(<AgentApprovalsMain remoteMachineId={null} />);
    await settle();
    await click('[data-approval-undo="rcpt-1"]');
    await settle();
    expect(calls[1]).toMatchObject({ action: "undo", init: { method: "POST", body: JSON.stringify({ receiptId: "rcpt-1" }) } });
    expect(get('[data-approval-receipt="rcpt-1"] [data-approval-status]')?.textContent).toBe("Undone");
    expect(container.querySelectorAll("[data-approval-receipt]")).toHaveLength(2);
  });

  it("finds what an agent did while the page is open, and stops asking when it closes", async () => {
    let receipts: ReadonlyArray<ControlReceiptView> = [];
    const calls = stubTasks(() => json({ serverNowMs: Date.now(), leases: [], receipts }));
    const { get } = await mount(<AgentApprovalsMain remoteMachineId={null} />);
    await settle();
    receipts = [receipt()];
    await act(async () => { await vi.advanceTimersByTimeAsync(10_000); });
    expect(get('[data-approval-receipt="rcpt-1"]')).not.toBeNull();
    await mounted.pop()!();
    const before = calls.length;
    await vi.advanceTimersByTimeAsync(60_000);
    expect(calls).toHaveLength(before);
  });

  it("says that the list could not be read, reads it again, and claims nothing for a host without it", async () => {
    let status = 503;
    stubTasks(() => status === 200 ? json(noTasks) : json({ code: "receipt_store_unavailable" }, status));
    const { get, click } = await mount(<AgentApprovalsMain remoteMachineId={null} />);
    await settle();
    expect(get("[data-approvals-error]")).not.toBeNull();
    expect(get("[data-approvals-empty]")).toBeNull();
    status = 200;
    await click("[data-approvals-error] button");
    await settle();
    expect(get("[data-approvals-empty]")).not.toBeNull();
    status = 404;
    await act(async () => { await vi.advanceTimersByTimeAsync(10_000); });
    expect(get("[data-approvals-empty]")).toBeNull();
    expect(get("[data-approvals-tasks-note]")).not.toBeNull();
  });
});

describe("waiting requests", () => {
  it("names how many wait and opens the inbox", async () => {
    const onOpenInbox = vi.fn();
    const { get, click } = await mount(<AgentApprovalsSection waitingCount={3} onOpenInbox={onOpenInbox} />);
    expect(get("[data-approvals-waiting]")?.textContent).toContain("Requests waiting for you: 3");
    await click("[data-approvals-waiting] button");
    expect(onOpenInbox).toHaveBeenCalledOnce();
  });
});
