// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeAll, describe, expect, it } from "vitest";
import type { MachineRef } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import { V1I18n } from "../i18n.tsx";
import { RemoteVaultLocationBanner } from "./RemoteVaultLocationBanner.tsx";

const SITE = "https://deploy.example";
const STUDIO: MachineRef = { nodeId: "node-a", name: "Mac Studio" };
const LINUX: MachineRef = { nodeId: "node-b", name: "Linux B" };
const item = {
  itemId: "sec_1",
  label: "DEPLOY_KEY",
  canonicalOrigin: SITE,
  kind: "secret",
  hostId: STUDIO.nodeId,
  hostName: STUDIO.name,
  updatedAt: "2026-12-24T00:00:00Z",
  allowCrossMachineAutoTransfer: false,
};

type Reply = { ok: boolean; value?: unknown; error?: { reason: string } };
type Sent = { type: string; machine?: MachineRef; action: { type: string } & Record<string, unknown> };
let cleanup = () => {};
beforeAll(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
});
afterEach(() => cleanup());

async function mount(
  options: {
    readonly status?: Record<string, unknown>;
    readonly items?: unknown[];
    readonly answer?: Reply;
    readonly kind?: string;
    readonly delivery?: string;
    readonly siteOrigin?: string | null;
  } = {},
) {
  const sent: Sent[] = [];
  const client = {
    watchHostStatus: (listener: (status: unknown, event: string) => void) => {
      listener(options.status ?? { remoteVault: true }, "status");
      return () => {};
    },
    command: async (body: Sent): Promise<Reply> => {
      sent.push(body);
      if (body.action.type === "locate") return { ok: true, value: { remoteVault: { items: options.items ?? [item] } } };
      return options.answer ?? { ok: true, value: {} };
    },
  } as unknown as HostClient;
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  cleanup = () => {
    act(() => root.unmount());
    container.remove();
  };
  await act(async () => {
    root.render(
      <V1I18n>
        <form>
          <RemoteVaultLocationBanner
            client={client}
            threadId="t-1"
            requestId="q-1"
            machine={LINUX}
            machineName={LINUX.name}
            kind={options.kind ?? "secret"}
            delivery={options.delivery}
            siteOrigin={options.siteOrigin === undefined ? SITE : options.siteOrigin}
            disabled={false}
          />
          <input aria-label="value" />
        </form>
      </V1I18n>,
    );
  });
  const find = (selector: string) => container.querySelector<HTMLElement>(selector);
  const click = (selector: string) => act(async () => find(selector)!.click());
  return { container, sent, find, click };
}

describe("RemoteVaultLocationBanner", () => {
  it("says where the item is and where the task runs", async () => {
    const { container, sent } = await mount();
    expect(container.textContent).toContain("Saved on Mac Studio. This task is running on Linux B.");
    expect(sent).toEqual([
      { type: "remote_vault", threadId: "t-1", requestId: "q-1", machine: LINUX, action: { type: "locate" } },
    ]);
  });

  it("shows nothing without an item, and asks an older host nothing", async () => {
    expect((await mount({ items: [] })).find("[data-remote-vault]")).toBeNull();
    cleanup();
    const older = await mount({ status: { secretIntake: true } });
    expect(older.sent).toEqual([]);
    expect(older.find("[data-remote-vault]")).toBeNull();
  });

  it("asks nothing for a code, a card, a file or a request without a site", async () => {
    for (const options of [{ kind: "code" }, { kind: "card" }, { delivery: "file" }, { siteOrigin: null }]) {
      expect((await mount(options)).sent).toEqual([]);
      cleanup();
    }
  });

  it("offers a login to run there but never to send half of it", async () => {
    const { find } = await mount({ kind: "login" });
    expect(find("[data-remote-vault-run]")).not.toBeNull();
    expect(find("[data-remote-vault-send]")).toBeNull();
  });

  it("asks to run the step there", async () => {
    const { sent, find, click } = await mount();
    await click("[data-remote-vault-run]");
    expect(sent[1]?.action).toEqual({ type: "run_there", vaultHost: STUDIO, itemId: "sec_1" });
    expect(find("[role=status]")?.textContent).toBe("The agent was told to run this step on Mac Studio.");
    expect(find("[data-remote-vault-run]")).toBeNull();
  });

  it("sends once for the site on the card", async () => {
    const { sent, find, click } = await mount();
    await click("[data-remote-vault-send]");
    expect(sent[1]?.action).toEqual({
      type: "transfer_once",
      vaultHost: STUDIO,
      itemId: "sec_1",
      canonicalOrigin: SITE,
    });
    expect(find("[role=status]")?.textContent).toBe("Sent once from Mac Studio. Linux B does not save it.");
  });

  it("says where to approve when this machine may not, and keeps the choices", async () => {
    const { find, click } = await mount({ answer: { ok: false, error: { reason: "approve_on_vault_host" } } });
    await click("[data-remote-vault-send]");
    expect(find("[role=alert]")?.textContent).toContain("Open this request in the GOAT window on Mac Studio");
    expect(find("[data-remote-vault-run]")).not.toBeNull();
  });

  it("does not claim that nothing was sent when the answer was lost", async () => {
    const { find, click } = await mount({ answer: { ok: false, error: { reason: "unknown_outcome" } } });
    await click("[data-remote-vault-send]");
    expect(find("[role=alert]")?.textContent).toContain("It may have been sent");
  });

  it("goes away for typing and puts the cursor in the form", async () => {
    const { find, click } = await mount();
    await click("[data-remote-vault-type]");
    expect(find("[data-remote-vault]")).toBeNull();
    expect(document.activeElement).toBe(find("input"));
  });
});
