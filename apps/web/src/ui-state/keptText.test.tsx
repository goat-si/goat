// @vitest-environment jsdom
// Typed text outlives its form for as long as the app is open, and only for the account and host it was typed for.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it } from "vitest";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { hostUiScopes } from "../host/hostIdentity.ts";
import { machineScopedClient } from "../host/machineScopedClient.ts";
import { memoryStorage } from "../host/outbox.ts";
import { remoteBotsClient } from "../host/remoteBotsClient.ts";
import { OfflineTransport } from "../host/transport.ts";
import { joinKept, leftOfKept } from "./joinKept.ts";
import { createKeptStore, keptPlace, keptStoreOf, unlessChanged, useKeptText, type KeepText } from "./keptText.ts";

let root: Root;
let container: HTMLElement;
const clients: HostClient[] = [];

function newClient(scope?: string): HostClient {
  const client = new HostClient(new OfflineTransport(), { outbox: memoryStorage(), cache: null, demo: null });
  if (scope) hostUiScopes.set(client, scope);
  clients.push(client);
  return client;
}

beforeEach(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});
afterEach(() => {
  act(() => root.unmount());
  container.remove();
  for (const client of clients.splice(0)) client.close();
});

let keep: KeepText<string>;
function Field({ place }: { place: string }) {
  const [text, setText] = useKeptText<string>(place);
  keep = setText;
  return <p>{text ?? "(empty)"}</p>;
}
const show = (client: HostClient | null, place: string | null) => act(() => {
  const field = place === null ? null : <Field place={place} />;
  root.render(client ? <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>{field}</HostProvider> : field);
});

it("keeps text per form and thing while the form is away", () => {
  const client = newClient();
  show(client, keptPlace("issue-comment", 7));
  act(() => keep("half a sentence"));
  expect(container.textContent).toBe("half a sentence");
  show(client, null);
  show(client, keptPlace("issue-comment", 8));
  expect(container.textContent).toBe("(empty)");
  show(client, keptPlace("issue-comment", 7));
  expect(container.textContent).toBe("half a sentence");
  act(() => keep(undefined));
  expect(container.textContent).toBe("(empty)");
});

it("gives the same owner its text back after a host restart, and nobody else", () => {
  const place = keptPlace("issue-comment", 7);
  show(newClient("owner-a"), place);
  act(() => keep("mine"));
  // The host issues a new credential when it restarts, so the window gets a new client for the same owner. Until the
  // account is confirmed again there is a client without an owner.
  show(newClient(), place);
  expect(container.textContent).toBe("(empty)");
  show(newClient("owner-a"), place);
  expect(container.textContent).toBe("mine");
  show(newClient("owner-b"), place);
  expect(container.textContent).toBe("(empty)");
  // The other account ended the first one's text for good.
  show(newClient("owner-a"), place);
  expect(container.textContent).toBe("(empty)");
});

it("leaves the next owner's text alone when something of the one before ends late", () => {
  const place = keptPlace("issue-comment", 7);
  const before = newClient("owner-a");
  keptStoreOf(before).update(place, () => "sent by a");
  const now = newClient("owner-b");
  keptStoreOf(now).update(place, () => "typed by b");
  keptStoreOf(before).update(place, unlessChanged<unknown>("sent by a"));
  expect(keptStoreOf(before).get(place)).toBeUndefined();
  expect(keptStoreOf(now).get(place)).toBe("typed by b");
});

it("drops a sent text that was joined to an earlier one meanwhile, and nothing else", () => {
  const place = keptPlace("issue-comment", 7);
  const unconfirmed = keptStoreOf(newClient());
  const owner = keptStoreOf(newClient("owner-a"));
  const send = (more?: string) => {
    unconfirmed.update(place, () => undefined);
    owner.update(place, () => "earlier");
    const store = createKeptStore<unknown>();
    store.update(place, () => "sent");
    store.moveTo(owner, joinKept, leftOfKept);
    expect(owner.get(place)).toBe("earlier\n\nsent");
    if (more) owner.update(place, () => more);
    store.update(place, unlessChanged<unknown>("sent"));
    return owner.get(place);
  };
  expect(send()).toBe("earlier");
  expect(send("earlier\n\nsent, and more")).toBe("earlier\n\nsent, and more");
});

it("leaves nothing of an earlier text that was all in what was sent", () => {
  const left = (place: string, earlier: unknown, sent: unknown) => {
    const owner = createKeptStore<unknown>(), store = createKeptStore<unknown>();
    owner.update(place, () => earlier);
    store.update(place, () => sent);
    store.moveTo(owner, joinKept, leftOfKept);
    store.update(place, unlessChanged<unknown>(sent));
    return owner.get(place);
  };
  const comment = keptPlace("issue-comment", 7);
  expect(left(comment, "same", "same")).toBeUndefined();
  expect(left(comment, "same", "same ")).toBeUndefined();
  expect(left(comment, "same", "same, and more")).toBeUndefined();
  expect(left(comment, "same, and more", "same")).toBe("same, and more");
  // The version an edit began from and the time of a routine are not text.
  expect(left(keptPlace("artifact", null, "a"), { text: "same", base: 3 }, { text: "same", base: 4 })).toBeUndefined();
  const issue = (repository: string, body = "same") => ({ title: "Same", body, repository: { title: repository, cwd: "/w", host: "github.com", repository } });
  expect(left(keptPlace("new-issue", "p"), issue("acme/w"), issue("Acme/W"))).toBeUndefined();
  // The same text for another repository was not sent there.
  expect(left(keptPlace("new-issue", "p"), issue("acme/open"), issue("acme/w"))).toEqual(issue("acme/open"));
  // What has no text of its own can still hold a choice.
  expect(left(keptPlace("inbox-answer", null, "t", "r"), { optionId: "yes", text: "" }, { optionId: null, text: "sent" })).toEqual({ optionId: "yes", text: "" });
});

it("treats a page scoped to another machine as the same session", () => {
  const client = newClient();
  const machine = { nodeId: "studio", name: "Studio" };
  expect(keptStoreOf(machineScopedClient(client, machine, new Set()))).toBe(keptStoreOf(client));
  expect(keptStoreOf(remoteBotsClient(machineScopedClient(client, machine, new Set()), machine, () => {}))).toBe(keptStoreOf(client));
});

it("forgets sent text also when its form is gone, but not what was typed after the send", () => {
  const client = newClient();
  const place = keptPlace("issue-comment", 7);
  show(client, place);
  const whileOpen = keep;
  act(() => whileOpen("sent"));
  show(client, null);
  act(() => whileOpen(unlessChanged("sent")));
  show(client, place);
  expect(container.textContent).toBe("(empty)");
  act(() => keep("sent and more"));
  act(() => keep(unlessChanged("sent")));
  expect(container.textContent).toBe("sent and more");
});

it("forgets a sent form that was written the same once more", () => {
  const store = createKeptStore<{ readonly title: string }>();
  const sent = { title: "Plan" };
  store.update("form", () => sent);
  store.update("form", () => ({ title: "Plan B" }));
  store.update("form", unlessChanged(sent));
  expect(store.get("form")).toEqual({ title: "Plan B" });
  store.update("form", () => ({ title: "Plan" }));
  store.update("form", unlessChanged(sent));
  expect(store.get("form")).toBeUndefined();
});

it("is plain state without a host", () => {
  show(null, "a");
  act(() => keep("alone"));
  expect(container.textContent).toBe("alone");
  show(null, null);
  show(null, "a");
  expect(container.textContent).toBe("(empty)");
});
