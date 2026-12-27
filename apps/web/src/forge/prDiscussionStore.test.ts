import { afterEach, expect, it } from "vitest";
import { HostClient } from "../host/client.ts";
import { hostUiScopes } from "../host/hostIdentity.ts";
import { memoryStorage } from "../host/outbox.ts";
import { OfflineTransport } from "../host/transport.ts";
import { keptStoreOf } from "../ui-state/keptText.ts";
import type { ForgePort } from "./forgePort.ts";
import { discussionStore } from "./prDiscussionStore.ts";

const clients: HostClient[] = [];
afterEach(() => { for (const client of clients.splice(0)) client.close(); });

/** The discussion of a window whose client was made for `owner`; every client has its own forge port. */
function session(owner?: string) {
  const client = new HostClient(new OfflineTransport(), { outbox: memoryStorage(), cache: null, demo: null });
  clients.push(client);
  if (owner) hostUiScopes.set(client, owner);
  return discussionStore({} as ForgePort, keptStoreOf(client));
}

it("gives an unsent comment to the same owner's next client, without the state of the old one's actions", () => {
  session("owner-a").update("pr-1", (current) => ({ ...current, pending: true, drafts: { composer: "Half a review" } }));
  const next = session("owner-a");
  expect(next.get("pr-1")).toMatchObject({ pending: false, drafts: { composer: "Half a review" } });
  expect(next.get("pr-1")).toBe(next.get("pr-1"));
  expect(next.get("pr-2").drafts).toEqual({});
});

it("gives it to nobody else", () => {
  session("owner-a").update("pr-1", (current) => ({ ...current, drafts: { composer: "Mine" } }));
  expect(session("owner-b").get("pr-1").drafts).toEqual({});
  session().update("pr-1", (current) => ({ ...current, drafts: { composer: "Not confirmed" } }));
  expect(session().get("pr-1").drafts).toEqual({});
});
