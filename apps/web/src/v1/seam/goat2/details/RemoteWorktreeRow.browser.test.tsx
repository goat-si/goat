// Owner request 2026-12-07: in the details card of a thread on another machine, removing its worktree is a quiet
// trailing icon in the "Worktree · <machine>" row, shown on row hover or keyboard focus (always on touch), never a
// standalone outline "Remove" button on its own line. The confirm dialog and the owner's error text stay.
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { page, userEvent } from "vitest/browser";
import type { ClientFrame, HostFrame, ThreadCard } from "@goat2/contracts-rs";
import { HostClient } from "../../../../host/client";
import type { ConnectionState, Transport } from "../../../../host/transport";
import { memoryStorage } from "../../../../host/outbox";
import { demoWorld } from "../../../../host/demoWorld";
import { HostProvider } from "../../../../host/HostProvider";
import { threadKey } from "../../../../host/threadIdentity";
import { useRightPanelStore } from "../../../rightPanelStore";
import { rightPanelThreadRef } from "../rightPanel/V1ThreadRightPanel";
import { V1I18n } from "../i18n";
import { V1StartedThreadCanvas, V1StartedThreadDetailsProvider, V1ThreadDetailsPopover } from "./V1ThreadDetailsPopover";

class Owner implements Transport {
  state: ConnectionState = "open";
  sent: ClientFrame[] = [];
  private cbs = new Set<(frame: HostFrame) => void>();
  send(frame: ClientFrame) {
    this.sent.push(frame);
    queueMicrotask(() => {
      if (frame.type === "subscribe_host_status") this.emit({ type: "host_status", subId: frame.subId, forge: true, remotePanels: true, remoteRemoveWorktree: true } as HostFrame);
      else if (frame.type === "remove_worktree") this.emit({ type: "command_result", reqId: frame.reqId, ok: false, error: { code: "failed_precondition", reason: "busy", message: "The worktree has unsaved changes", retryable: false } } as HostFrame);
    });
  }
  onFrame(cb: (frame: HostFrame) => void) { this.cbs.add(cb); return () => { this.cbs.delete(cb); }; }
  onState() { return () => {}; }
  emit(frame: HostFrame) { for (const cb of this.cbs) cb(frame); }
  close() {}
}

const machine = { nodeId: "remote-node", name: "macbookpro2" };
const base = Object.values(demoWorld().threads)[0]!.card;
const remoteCard = {
  ...base, id: "remote-worktree-thread", machine, engine: { ...base.engine, cwd: "/repo" },
  workspace: { ...(base.workspace ?? {}), mode: "worktree", worktreePath: "/remote/worktrees/feature", root: "/repo", branch: "feature" },
} as ThreadCard;

const cleanups: Array<() => void> = [];
afterEach(() => { for (const cleanup of cleanups.splice(0)) cleanup(); });

async function mountDetails() {
  await page.viewport(1100, 900);
  const transport = new Owner();
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: { load: () => ({ cards: { [threadKey(remoteCard.id, machine)]: remoteCard }, bots: {}, lines: {} }), save: () => {} }, demo: "test" });
  const container = document.createElement("div");
  container.style.cssText = "display:flex;flex-direction:column;height:100dvh;width:100%;position:relative";
  document.body.append(container);
  const root = createRoot(container);
  const ref = rightPanelThreadRef(remoteCard.id);
  useRightPanelStore.getState().setThreadPanelOpen(ref, "inline", true);
  cleanups.push(() => { root.unmount(); client.close(); useRightPanelStore.getState().removeThread(ref); container.remove(); });
  root.render(
    <V1I18n>
      <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
        <V1StartedThreadDetailsProvider>
          <div data-chat-header="" style={{ alignItems: "center", display: "flex", flexShrink: 0, height: 40, justifyContent: "flex-end", paddingRight: 13 }}>
            <button type="button" data-testid="header-outside">Header</button>
            <V1ThreadDetailsPopover threadId={remoteCard.id} card={remoteCard} cards={{ [remoteCard.id]: remoteCard }} />
          </div>
          <V1StartedThreadCanvas threadId={remoteCard.id} card={remoteCard} cards={{ [remoteCard.id]: remoteCard }}>
            <div style={{ flex: 1 }}><button type="button" data-testid="timeline-outside">Timeline</button></div>
          </V1StartedThreadCanvas>
        </V1StartedThreadDetailsProvider>
      </HostProvider>
    </V1I18n>,
  );
  const row = () => document.querySelector<HTMLElement>("[data-thread-panel-run-context]");
  await expect.poll(row, { timeout: 5000 }).not.toBeNull();
  return { transport, row };
}

const opacity = (el: Element) => getComputedStyle(el).opacity;

it("shows Remove worktree as a trailing icon in the Worktree row, on hover or focus, and confirms before removing", async () => {
  const { transport, row } = await mountDetails();
  const remove = () => document.querySelector<HTMLButtonElement>('button[aria-label="Remove worktree"]');
  await expect.poll(remove).not.toBeNull();
  // Inside the "Worktree · macbookpro2" row, on the same line as its folder icon, never a standalone outline button.
  expect(row()!.contains(remove())).toBe(true);
  expect(row()!.textContent).toContain("macbookpro2");
  const middle = (el: Element) => { const box = el.getBoundingClientRect(); return (box.top + box.bottom) / 2; };
  const folderIcon = row()!.querySelector("[data-composer-context-control] svg:last-of-type")!;
  expect(Math.abs(middle(remove()!) - middle(folderIcon))).toBeLessThanOrEqual(3);
  expect([...document.querySelectorAll("button")].filter((b) => b.textContent?.trim() === "Remove")).toHaveLength(0);

  // Hidden until the row is hovered.
  await expect.poll(() => opacity(remove()!)).toBe("0");
  await userEvent.hover(row()!);
  await expect.poll(() => opacity(remove()!)).toBe("1");
  await userEvent.hover(page.getByTestId("timeline-outside"));
  await expect.poll(() => opacity(remove()!)).toBe("0");

  // Reachable by Tab, and shown while it has focus.
  page.getByTestId("header-outside").element().focus();
  for (let i = 0; i < 60 && document.activeElement !== remove(); i++) await userEvent.tab();
  expect(document.activeElement).toBe(remove());
  await expect.poll(() => opacity(remove()!)).toBe("1");

  // Opens the confirm dialog; Cancel sends nothing.
  await userEvent.keyboard("{Enter}");
  await expect.element(page.getByRole("alertdialog")).toBeVisible();
  await userEvent.click(page.getByRole("alertdialog").getByRole("button", { name: "Cancel" }));
  expect(transport.sent.filter((frame) => frame.type === "remove_worktree")).toHaveLength(0);

  // Confirmed: the owner's refusal shows compactly under the row.
  await userEvent.click(remove()!);
  await userEvent.click(page.getByRole("alertdialog").getByRole("button", { name: "Remove", exact: true }));
  const alert = () => document.querySelector<HTMLElement>('[role="alert"]');
  await expect.poll(() => alert()?.textContent).toBe("The worktree has unsaved changes");
  expect(transport.sent.filter((frame) => frame.type === "remove_worktree")).toHaveLength(1);
  expect(row()!.contains(alert())).toBe(true);
  expect(alert()!.getBoundingClientRect().top).toBeGreaterThanOrEqual(row()!.querySelector("[data-composer-context-control]")!.getBoundingClientRect().bottom - 1);
});

