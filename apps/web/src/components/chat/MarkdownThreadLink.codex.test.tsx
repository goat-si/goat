// @vitest-environment jsdom
// #7315: a Codex app link (codex://threads/<session uuid>) in a message opens the thread that session is here, and stays
// the text it was when there is none.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import { EnvironmentId } from "@goat2/contracts";
import type { ThreadCard } from "@goat2/contracts-rs";
import type { HostClient } from "../../host/client.ts";
import { HostProvider } from "../../host/HostProvider.tsx";
import { emptyState } from "../../host/store.ts";
import { threadKey } from "../../host/threadIdentity.ts";
import { setGoat2Navigator } from "../../npm-shims/tanstack-react-router.tsx";
import ChatMarkdown from "../ChatMarkdown.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const SESSION = "019a2b3c-4d5e-7f60-8a9b-0c1d2e3f4a5b";
const STUDIO = { nodeId: "peer-b", name: "Mac Studio" };
const card = (id: string, title: string, over: Partial<ThreadCard> = {}): ThreadCard => ({
  id, kind: "user", botId: null, title, projectId: null, parent: null,
  engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "gpt-6" }, runtimeMode: "full-access", cwd: "/repo" },
  engineRef: null, status: "idle", needsYou: null, latestAnswerExcerpt: "", children: { running: 0, total: 0 },
  followUpMode: "followup", archivedAt: null, updatedAt: "2026-12-25T12:00:00.000Z", epoch: "e1", appliedSeq: 1, cardSeq: 1, ...over,
}) as ThreadCard;

let cleanup: (() => void) | null = null;
afterEach(() => { cleanup?.(); cleanup = null; setGoat2Navigator(() => {}); });

async function render(text: string, cards: ReadonlyArray<ThreadCard>) {
  const state = emptyState();
  for (const c of cards) state.cards[threadKey(c.id, c.machine)] = c;
  const snapshot = { state, connection: "open" as const, fromCache: false, outbox: [], demo: null };
  const client = { getSnapshot: () => snapshot, subscribe: () => () => {}, setDocumentHidden: () => {}, watchForgeCapability: () => () => {} } as unknown as HostClient;
  const navigated: string[] = [];
  setGoat2Navigator((options) => void navigated.push(String(options.to)));
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  cleanup = () => { act(() => root.unmount()); host.remove(); };
  await act(async () => root.render(createElement(
    HostProvider,
    { value: { client, now: () => new Date(), desktop: false, build: null } } as Parameters<typeof HostProvider>[0],
    createElement(ChatMarkdown, { text, cwd: undefined, environmentId: EnvironmentId.make("goat2-local") }),
  )));
  return { host, navigated, button: () => host.querySelector<HTMLButtonElement>("[data-markdown-thread-link]") };
}

describe("Codex app links in a message", () => {
  it("opens the imported thread, under its own title", async () => {
    const { button, navigated } = await render("See [the login work](codex://threads/" + SESSION.toUpperCase() + ").", [card("codex-" + SESSION, "Fix the login redirect")]);
    expect(button()?.textContent).toBe("Fix the login redirect");
    act(() => button()!.click());
    expect(navigated).toEqual(["/goat2-local/codex-" + SESSION]);
  });

  it("opens a thread imported on another machine there", async () => {
    const { button, navigated } = await render("[x](codex://threads/" + SESSION + ")", [card("codex-" + SESSION, "On the studio", { machine: STUDIO })]);
    act(() => button()!.click());
    expect(navigated).toEqual(["/peer-b/codex-" + SESSION]);
  });

  it("opens the thread GOAT itself runs on that session", async () => {
    const { button, navigated } = await render("[x](codex://threads/" + SESSION + ")", [card("thr_a", "Started here", { engineRef: { driver: "codex", id: SESSION } })]);
    act(() => button()!.click());
    expect(navigated).toEqual(["/goat2-local/thr_a"]);
  });

  it("stays plain text when the session is not here", async () => {
    const { host, button } = await render("See [the login work](codex://threads/" + SESSION + ").", [card("thr_a", "Other")]);
    expect(button()).toBeNull();
    expect(host.querySelector("a")).toBeNull();
    expect(host.textContent).toContain("See the login work.");
  });

  it("gives any other codex: link nothing to open", async () => {
    const { host, button } = await render("[new](codex://threads/new) and [settings](codex://settings)", [card("codex-" + SESSION, "Imported")]);
    expect(button()).toBeNull();
    expect(host.innerHTML).not.toContain("codex://");
    expect(host.textContent).toContain("new and settings");
  });
});
