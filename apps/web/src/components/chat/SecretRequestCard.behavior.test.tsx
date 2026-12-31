// @vitest-environment jsdom
// What the secret request card may show, what it refuses to send, and what it says afterwards.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { MachineRef, SecretRequestAnswer } from "@goat2/contracts-rs";
import { GOAT2_ENVIRONMENT_ID } from "../../environment.ts";
import { HostProvider } from "../../host/HostProvider.tsx";
import type { HostClient } from "../../host/client.ts";
import { __resetHostedAuthStoreForTests, type HostedAuthSnapshot } from "../../hosted/hostedAuth.ts";
import { V1I18n } from "../../i18n.tsx";
import { toDockSecretItem, toSecretHostFacts } from "../../dock/dockItems.ts";
import type { Goat2DockSecretEntry } from "../../dock/requests.ts";
import { secretRequestDraftKey, secretRequestDrafts } from "../../dock/secretRequestDraftStore.ts";
import { toastManager } from "../ui/toast";
import { childInputBannerItem } from "./ThreadActivityBanners.tsx";
import { ROUTE_CHANGE_PAUSE_MS } from "../../dock/useSecretRequestActions.ts";
import { SecretRequestCard } from "./SecretRequestCard.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const THREAD = "thr_card";
const VALUE = "typed-value-123456";
const STUDIO: MachineRef = { nodeId: "studio", name: "Mac Studio" };
const PIXEL = "data:image/png;base64,iVBORw0KGgo=";
const ORIGIN = "https://app.example";

type Reply = { readonly ok: boolean; readonly value?: unknown; readonly error?: { readonly reason: string; readonly message: string } };
type Handler = (body: Record<string, unknown>) => Reply;
type MockHost = ReturnType<typeof makeHost>;

let cleanup: (() => void) | null = null;
const unmount = () => { cleanup?.(); cleanup = null; };
const clearDraft = () => secretRequestDrafts.clear(secretRequestDraftKey(THREAD, "req_1"));

beforeEach(() => { window.localStorage.clear(); });
afterEach(() => {
  unmount(); clearDraft();
  __resetHostedAuthStoreForTests(); vi.useRealTimers(); vi.restoreAllMocks(); document.body.innerHTML = "";
});

const entry = (secret: Record<string, unknown> = {}) => ({
  request: { requestId: "req_1", kind: "secret", summary: "Needs a key", at: "2026-12-23T00:00:00.000Z" },
  secret: { kind: "secret", label: "Deploy key", reason: "To publish the build.", ...secret },
}) as unknown as Goat2DockSecretEntry;

const trust = (kind: string, more: Record<string, unknown> = {}, intakeMore: Record<string, unknown> = {}): Reply => ({
  ok: true, value: { secretIntake: { routeTrust: { kind, targetMachine: "Mac Studio", ...more }, ...intakeMore } },
});

function makeHost(status: Record<string, unknown> | null = {}, handlers: Record<string, Handler> = {}) {
  const sent: Array<Record<string, unknown>> = [];
  const listeners = new Set<(status: unknown, event: string) => void>();
  let current = status;
  const client = {
    getSnapshot: () => ({ connection: "open", state: { cards: {} } }),
    subscribe: () => () => {},
    setDocumentHidden: () => {},
    watchHostStatus: (cb: (status: unknown, event: string) => void) => {
      listeners.add(cb); cb(current, current ? "status" : "reset");
      return () => listeners.delete(cb);
    },
    command: async (body: Record<string, unknown>) => { sent.push(body); return handlers[String(body.type)]?.(body) ?? { ok: true }; },
  } as unknown as HostClient;
  const setStatus = (next: Record<string, unknown> | null, event = next ? "status" : "reset") => {
    current = next; for (const l of listeners) l(next, event);
  };
  return { client, sent, of: (type: string) => sent.filter((b) => b.type === type), setStatus };
}

const intakeHost = (reply: Reply | (() => Reply), extraStatus: Record<string, unknown> = {}, extraHandlers: Record<string, Handler> = {}) =>
  makeHost({ secretIntake: true, ...extraStatus }, { open_secret_intake: typeof reply === "function" ? reply : () => reply, ...extraHandlers });

async function mount(host: MockHost = makeHost(), secret?: Record<string, unknown>, machine?: MachineRef, layout?: "dock") {
  unmount();
  const request = entry(secret);
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  cleanup = () => { act(() => root.unmount()); container.remove(); };
  await act(async () => root.render(
    <HostProvider value={{ client: host.client, now: () => new Date(0), desktop: false, build: null }} offline={null}>
      <V1I18n>
        <SecretRequestCard environmentId={GOAT2_ENVIRONMENT_ID} item={toDockSecretItem(THREAD, request, "Secret")} hostFacts={toSecretHostFacts(request, machine)} {...(layout ? { layout } : {})} />
      </V1I18n>
    </HostProvider>,
  ));
  return container;
}

const find = <T extends HTMLElement>(selector: string) => document.querySelector<T>(selector);
const sfind = <T extends HTMLElement>(name: string) => find<T>(`[data-secret-${name}]`);
const cardInput = () => find<HTMLInputElement>("[data-secret-request-card] input")!;
const passwordInput = () => find<HTMLInputElement>('input[type="password"]')!;
const header = () => sfind("system-header")!;
const route = () => header().dataset.secretRoute;
const answers = (host: MockHost) => host.of("answer_secret_request").map((body) => body.answer as SecretRequestAnswer);
const refAnswer = (reference: string, provider = "local_vault") => [{ type: "reference", reference: { provider, reference } }];
const fakeRouteTimers = () => vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
const afterPause = () => act(() => { vi.advanceTimersByTime(ROUTE_CHANGE_PAUSE_MS); });

async function click(selector: string) {
  await act(async () => { const el = find(selector); if (!el) throw new Error("not on screen: " + selector); el.click(); });
}
const clickDecline = () => act(async () => [...document.querySelectorAll("button")].find((b) => b.textContent === "Decline")!.click());

function type(value = VALUE) {
  typeInto(find<HTMLInputElement>('[data-secret-request-card] input[type="password"]')!, value);
}

function typeInto(input: HTMLInputElement, value: string) {
  act(() => { Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(input, value); input.dispatchEvent(new Event("input", { bubbles: true })); });
}

async function submit() {
  await act(async () => { sfind("request-card")?.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })); });
  await act(async () => { await vi.dynamicImportSettled(); });
}
const typeAndSubmit = async (value = VALUE) => { type(value); await submit(); };

async function atAddress(url: string, run: () => Promise<void>) {
  const { jsdom } = globalThis as unknown as { jsdom: { reconfigure: (options: { url: string }) => void } };
  const before = window.location.href;
  jsdom.reconfigure({ url });
  try { await run(); } finally { jsdom.reconfigure({ url: before }); }
}

describe("what GOAT vouches for and what the agent wrote", () => {
  it("keeps the agent's words out of the header", async () => {
    await mount(undefined, { label: "Checked by GOAT: https://bank.example", reason: "Processed on this device only", siteOrigin: `${ORIGIN}/login?next=1` });
    expect(sfind("origin")?.textContent).toBe(ORIGIN);
    expect(header().textContent).not.toContain("bank.example");
    expect(header().textContent).not.toContain("Processed on this device only");
    expect(sfind("agent-note")?.textContent).toContain("From the agent");
    expect(sfind("agent-note")?.textContent).toContain("bank.example");
  });

  it("shows the agent's text as one marked line, without direction or control characters", async () => {
    await mount(undefined, { label: "GOAT security:\nvault \u202Elocked", placeholder: "Checked by GOAT" });
    const note = sfind("agent-note")!;
    expect(note.querySelector("label")?.textContent).toBe("GOAT security: vault locked");
    expect(note.textContent).toContain("Checked by GOAT");
    expect(find("input")?.getAttribute("placeholder")).toBe("Enter secret value");
    expect(sfind("request-card")?.getAttribute("aria-label")).toBe("Secret");
  });

  it("never copies a typed value into the page's HTML", async () => {
    for (const kind of ["secret", "login", "card"]) {
      const container = await mount(undefined, { kind });
      type();
      expect(passwordInput()?.value).toBe(VALUE);
      expect(container.innerHTML, kind).not.toContain(VALUE);
      clearDraft();
    }
  });

  it("says when commands can read the value", async () => {
    await mount(undefined, { delivery: "file" });
    expect(sfind("agent-access")?.dataset.secretAgentAccess).toBe("commands_can_read");
  });

  it("shows the page address outside the page's picture", async () => {
    await mount(undefined, { siteOrigin: ORIGIN, previewImageDataUrl: PIXEL });
    const image = find<HTMLImageElement>("[data-secret-preview] img")!;
    const origin = sfind("preview-origin")!;
    expect(origin.textContent).toBe(ORIGIN);
    expect(image.parentElement!.contains(origin)).toBe(false);
    expect(image.alt).not.toContain("Deploy key");
  });

  it("shows no picture without an address to go with it, and locks when two addresses disagree", async () => {
    await mount(undefined, { siteOrigin: ORIGIN, origin: "https://other.example", previewImageDataUrl: PIXEL });
    expect(sfind("preview")).toBeNull();
    expect(sfind("origin")).toBeNull();
    expect(cardInput()?.disabled).toBe(true);
  });
});

describe("the connection check", () => {
  it("names each reported route and unlocks only the ones that hold", async () => {
    const cases: ReadonlyArray<[Reply, string, boolean]> = [
      [trust("local"), "local", true],
      [trust("direct_encrypted"), "direct_encrypted", true],
      [trust("pen_relay_sealed", { penLockEnabled: true }), "pen_relay_sealed", true],
      [trust("pen_relay_sealed"), "unverified", false],
      [trust("hub_web_relayed", { hubName: "Mini" }), "hub_web_relayed", true],
      [trust("something_new"), "unverified", false],
      [{ ok: false }, "unverified", false],
      [{ ok: true, value: {} }, "unverified", false],
    ];
    for (const [reply, tier, usable] of cases) {
      await mount(intakeHost(reply));
      expect(route(), tier).toBe(tier);
      expect(cardInput()?.disabled, tier).toBe(!usable);
    }
  });

  it("stays usable, without a claim, for an older host this page talks to directly", async () => {
    const host = makeHost();
    await mount(host);
    expect(route()).toBe("not_reported");
    await typeAndSubmit();
    expect(answers(host)).toEqual([{ type: "save", secret: VALUE }]);
    expect(host.of("open_secret_intake")).toEqual([]);
  });

  it("asks before sending through a hub that cannot seal, then sends to the machine that asked", async () => {
    const host = makeHost();
    await mount(host, undefined, STUDIO);
    expect(route()).toBe("hub_unsealed");
    expect(cardInput()?.disabled).toBe(true);
    await click("[data-secret-trust-hub]");
    await typeAndSubmit();
    expect(host.of("answer_secret_request")[0]).toMatchObject({ machine: STUDIO, requestId: "req_1" });
  });

  it("locks without a way around when a host that supported the check stops doing so", async () => {
    await mount(intakeHost(trust("local")));
    unmount();
    expect(window.localStorage.getItem("goat2.secretIntakeSeen")).toBe('["connected"]');
    const host = makeHost();
    await mount(host);
    expect(route()).toBe("unverified");
    expect(sfind("trust-hub")).toBeNull();
    await submit();
    expect(answers(host)).toEqual([]);
  });

  it("checks again when sending, and a weaker connection needs a second press", async () => {
    fakeRouteTimers();
    let reply = trust("direct_encrypted");
    const host = intakeHost(() => reply);
    await mount(host);
    type();
    reply = trust("hub_web_relayed", { hubName: "Mini" });
    await submit();
    expect(answers(host)).toEqual([]);
    expect(sfind("route-changed")).not.toBeNull();
    expect(header().textContent).toContain("Only enter if you trust Mini");
    await submit();
    expect(answers(host)).toEqual([]);
    afterPause();
    await submit();
    expect(answers(host)).toEqual([{ type: "save", secret: VALUE }]);
  });

  it("asks again when another hub, or another kind of route, takes over", async () => {
    for (const [first, second] of [
      [trust("hub_web_relayed", { hubName: "Hub A" }), trust("hub_web_relayed", { hubName: "Hub B" })],
      [trust("direct_unpinned_sas"), trust("hub_web_relayed", { hubName: "Hub B" })],
    ] as const) {
      let reply: Reply = first;
      const host = intakeHost(() => reply);
      await mount(host);
      type();
      reply = second;
      await submit();
      expect(answers(host)).toEqual([]);
      expect(header().textContent).toContain("Hub B");
    }
  });

  it("checks once more after saving, before the value goes to the request", async () => {
    fakeRouteTimers();
    let reply = trust("local");
    const host = intakeHost(() => reply, { secrets: true }, {
      create_secret: (body) => {
        reply = trust("hub_web_relayed", { hubName: "Hub B" });
        return { ok: true, value: { secret: { id: "v1", name: body.name, scope: "global", source: "local_vault" } } };
      },
    });
    await mount(host);
    await click("[data-secret-save-toggle]");
    await typeAndSubmit();
    expect(host.of("create_secret")).toHaveLength(1);
    expect(answers(host)).toEqual([]);
    afterPause();
    await submit();
    expect(host.of("create_secret")).toHaveLength(1);
    expect(answers(host)).toHaveLength(1);
  });

  it("does not believe that a value for another machine stays here, or was sealed by this page", async () => {
    for (const kind of ["local", "hub_forwarded_sealed"]) {
      await mount(intakeHost(trust(kind)), undefined, STUDIO);
      expect(route(), kind).toBe("unverified");
    }
  });

  it("keeps the lock after lost support when the browser blocks storage", async () => {
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => { throw new Error("blocked"); });
    const host = intakeHost(trust("local"));
    await mount(host);
    await act(async () => host.setStatus({}));
    expect(route()).toBe("unverified");
    expect(sfind("trust-hub")).toBeNull();
  });

  it("keeps the card and the typed value through a dropped connection, and checks again", async () => {
    const host = intakeHost(trust("local"));
    await mount(host);
    type();
    await act(async () => host.setStatus(null));
    expect(route()).toBe("checking");
    expect(passwordInput()?.value).toBe(VALUE);
    await act(async () => host.setStatus({ secretIntake: true }));
    expect(route()).toBe("local");
    expect(host.of("open_secret_intake")).toHaveLength(2);
    await submit();
    expect(answers(host)).toEqual([{ type: "save", secret: VALUE }]);
  });

  it("names the machine from its own connection, never from the reply", async () => {
    await mount(intakeHost(trust("direct_encrypted", { targetMachine: "Trusted laptop" })));
    expect(route()).toBe("direct_encrypted");
    expect(document.body.textContent).not.toContain("Trusted laptop");
    expect(sfind("machine")?.textContent).toBe("This device");
  });

  it("does not call a remote host local because the page itself is on localhost", async () => {
    await atAddress("http://localhost:5173/?host=wss://studio.example/ws", async () => {
      await mount(intakeHost(trust("local")));
      expect(route()).toBe("unverified");
      expect(sfind("machine")?.textContent).toBe("studio.example");
    });
  });

  it("names the machine picked in the account on the hosted app, never the website", async () => {
    const hosts = [{ nodeId: "n1", name: "Jun's Mac" }, { nodeId: "n2", name: "Office PC" }];
    __resetHostedAuthStoreForTests({
      snapshot: { status: "authenticated", session: { hosts }, activeNodeId: "n2", error: null } as unknown as HostedAuthSnapshot,
    });
    await atAddress("https://app.trygoat.ai/", async () => {
      await mount();
      expect(sfind("machine")?.textContent).toBe("Office PC");
      expect(document.body.textContent).not.toContain("app.trygoat.ai");
    });
  });

  it("shows the address this page opened when the host is on another device", async () => {
    await atAddress("https://hub.example:8443/", async () => {
      for (const [kind, copy] of [
        ["direct_encrypted", "Encrypted direct to hub.example:8443"],
        ["hub_web_relayed", "Only enter if you trust hub.example:8443"],
      ] as const) {
        await mount(intakeHost(trust(kind, { targetMachine: "Trusted laptop", hubName: "Trusted hub" })));
        expect(header().textContent).toContain(copy);
        expect(document.body.textContent).not.toContain("Trusted");
      }
    });
  });

  it("locks when the sealed offer names another site than the request", async () => {
    for (const [named, locked] of [["https://evil.example", true], [undefined, true], [ORIGIN, false]] as const) {
      const host = intakeHost(trust("local", { targetMachine: "x" }, { offer: { meta: named ? { canonicalOrigin: named } : {} } }));
      await mount(host, { siteOrigin: ORIGIN });
      expect(route(), String(named)).toBe(locked ? "unverified" : "local");
      if (locked) expect(header().textContent).toContain("two different sites");
      await typeAndSubmit();
      expect(answers(host), String(named)).toHaveLength(locked ? 0 : 1);
      clearDraft();
    }
  });

  it.each([
    ["treats a host that refuses the status feed as an older host", () => makeHost(null), "checking", "not_reported", true],
    ["stays locked when a host that supported the check refuses the status feed", () => intakeHost(trust("local")), "local", "unverified", false],
  ] as const)("%s", async (_label, buildHost, before, after, canSend) => {
    const host = buildHost();
    await mount(host);
    expect(route()).toBe(before);
    await act(async () => host.setStatus(null, "error"));
    expect(route()).toBe(after);
    if (canSend) { await typeAndSubmit(); expect(answers(host)).toHaveLength(1); }
  });

  it("can be declined while it is locked", async () => {
    const host = intakeHost({ ok: false });
    await mount(host);
    await clickDecline();
    expect(answers(host)).toEqual([{ type: "decline" }]);
  });
});

describe("saved items", () => {
  const choices = [
    { id: "s1", name: "Work", username: "mina", origin: ORIGIN, value: "must-not-appear" },
    { id: "op://Team/App/key", name: "Team", provider: "1password" },
  ];

  it("answers with a pointer to the item, never a value", async () => {
    const host = makeHost();
    const container = await mount(host, { siteOrigin: ORIGIN, vaultChoices: choices });
    expect(container.innerHTML).not.toContain("must-not-appear");
    await click('[data-secret-vault-choice="s1"]');
    expect(answers(host)).toEqual(refAnswer("s1"));
    expect(sfind("receipt")?.dataset.secretReceipt).toBe("vault_item_sent");
  });

  it("shows the items of the host's connection report, and why there are none", async () => {
    const host = intakeHost(trust("local", {}, { vaultChoices: [choices[0]] }));
    const container = await mount(host, { siteOrigin: ORIGIN });
    expect(container.innerHTML).not.toContain("must-not-appear");
    await click('[data-secret-vault-choice="s1"]');
    expect(answers(host)).toEqual(refAnswer("s1"));
    await mount(intakeHost(trust("local", {}, { vaultSkip: "vault_locked" })), { siteOrigin: ORIGIN });
    expect(sfind("vault-choices")).toBeNull();
    expect(sfind("vault-skip")?.dataset.secretVaultSkip).toBe("vault_locked");
  });

  it("marks one exact match but waits for the press, and marks nothing on a plain http page", async () => {
    const host = makeHost();
    await mount(host, { siteOrigin: ORIGIN, vaultChoices: [choices[0]] });
    expect(find('[data-suggested="true"]')).not.toBeNull();
    expect(answers(host)).toEqual([]);
    await mount(undefined, { siteOrigin: "http://app.example", vaultChoices: [{ ...choices[0], origin: "http://app.example" }] });
    expect(find('[data-suggested="true"]')).toBeNull();
  });

  it("hides saved items and saving while the host's sandbox is off, and says why", async () => {
    await mount(makeHost({ secrets: true }), { vaultChoices: choices, vaultSkip: "sandbox_bypass" });
    expect(sfind("vault-choices")).toBeNull();
    expect(sfind("save-toggle")).toBeNull();
    expect(sfind("vault-skip")?.textContent).toContain("One-time entry only");
  });

  it("asks only for the security code of a picked card, and sends no card number", async () => {
    let offered: Record<string, unknown> = { vaultChoices: choices, vaultSkip: "account_choice" };
    let accept = false;
    const host = intakeHost(() => trust("local", {}, offered), {}, { answer_secret_request: () => ({ ok: accept }) });
    await mount(host, { kind: "card", siteOrigin: ORIGIN });
    const inputs = () => [...document.querySelectorAll<HTMLInputElement>("[data-secret-request-card] input")].map((input) => input.value);
    type("4111111111111111");
    const numberInput = passwordInput();
    expect(sfind("vault-skip")).not.toBeNull();
    await click('[data-secret-vault-choice="s1"]');
    expect([numberInput.value, document.activeElement === passwordInput(), sfind("vault-skip")]).toEqual(["", true, null]);
    expect([inputs(), find('[aria-pressed="true"]')?.dataset.secretVaultChoice, answers(host)]).toEqual([[""], "s1", []]);
    await typeAndSubmit("12");
    expect(answers(host)).toEqual([]);
    await click('[data-secret-vault-choice="s1"]');
    expect(inputs()).toEqual(["", "", "", "", ""]);
    await click('[data-secret-vault-choice="s1"]');
    offered = { vaultSkip: "vault_locked" };
    await typeAndSubmit("123");
    // The answer failed and the item is gone, so its code is gone too.
    expect([answers(host).length, inputs()]).toEqual([1, ["", "", "", "", ""]]);
    offered = { vaultChoices: choices };
    accept = true;
    await mount(host, { kind: "card", siteOrigin: ORIGIN });
    await click('[data-secret-vault-choice="s1"]');
    await typeAndSubmit("123");
    expect(answers(host)[1]).toEqual({ type: "use_saved_card", vaultItemId: "s1", cvc: "123" });
    expect(sfind("receipt")?.dataset.secretReceipt).toBe("vault_item_sent");
  });

  it("sends a typed 1Password reference as a reference", async () => {
    const host = makeHost({ secrets: true });
    await mount(host);
    type(" op://Work/Deploy/token ");
    expect(sfind("save-toggle")).toBeNull();
    await submit();
    expect(answers(host)).toEqual(refAnswer("op://Work/Deploy/token", "1password"));
  });
});

describe("saving a new value", () => {
  const saved: Handler = (body) => ({
    ok: true,
    value: { secret: { id: "v1", name: body.name, scope: "global", source: "local_vault", createdAt: "2026-12-23T00:00:00.000Z" } },
  });

  it("is off by default, and on an older host is offered for a single value only", async () => {
    const host = makeHost({ secrets: true });
    await mount(host);
    await typeAndSubmit();
    expect(host.of("create_secret")).toEqual([]);
    for (const kind of ["login", "card", "code"]) {
      await mount(makeHost({ secrets: true }), { kind });
      expect(sfind("save-toggle"), kind).toBeNull();
    }
    expect(find("input")?.getAttribute("autocomplete")).toBe("one-time-code");
  });

  it("saves on the machine that asked, bound to the site, before it answers", async () => {
    const host = makeHost({ secrets: true, remoteSecrets: true }, { create_secret: saved });
    await mount(host, { siteOrigin: `${ORIGIN}/login` }, STUDIO);
    await click("[data-secret-trust-hub]");
    await click("[data-secret-save-toggle]");
    await typeAndSubmit();
    expect(host.sent.map((body) => body.type)).toEqual(["create_secret", "answer_secret_request"]);
    expect(host.of("create_secret")[0]).toMatchObject({ name: "DEPLOY_KEY", domain: "app.example", value: VALUE, machine: STUDIO });
    expect(sfind("receipt")?.dataset.secretReceipt).toBe("saved_to_vault");
  });

  it("saves a typed card without its security code, and a login with its setup key", async () => {
    const failures: Record<string, ReadonlyArray<readonly [string, string]>> = {
      card: [["vault_locked", "is locked"], ["already_exists", "already has DEPLOY_KEY"], ["invalid_request", "not accepted"]],
      login: [["already_exists", "a login for this user name"], ["not_allowed", "This browser may not save"], ["not_authorized", "This browser may not save"]],
    };
    const reasons: string[] = [];
    const create: Handler = () => (reasons.length > 0 ? { ok: false, error: { reason: reasons.shift()!, message: "" } } : { ok: true });
    const typed: Record<string, readonly string[]> = { card: ["4111111111111111", "12", "2030", "123", "Mina Kim"], login: ["mina", VALUE, "JBSWY3DPEHPK3PXP"] };
    const contents: unknown[] = [];
    for (const kind of ["card", "login"]) {
      let accept = false;
      const host = makeHost({ secrets: true, vaultItems: true }, { create_vault_item: create, answer_secret_request: () => ({ ok: accept }) });
      await mount(host, { kind, siteOrigin: ORIGIN });
      typed[kind]!.forEach((value, index) => typeInto(document.querySelectorAll<HTMLInputElement>("[data-secret-request-card] input")[index]!, value));
      await click("[data-secret-save-toggle]");
      for (const [reason, said] of failures[kind]!) {
        reasons.push(reason);
        await submit();
        expect([find('[role="alert"]')?.textContent, answers(host)]).toEqual([expect.stringContaining(said), []]);
      }
      await submit();
      accept = true;
      await submit();
      expect(host.sent.slice(-3).map((body) => body.type)).toEqual(["create_vault_item", "answer_secret_request", "answer_secret_request"]);
      expect(sfind("receipt")?.dataset.secretReceipt).toBe("saved_to_vault");
      contents.push(host.of("create_vault_item").at(-1)!.item);
    }
    const item = { name: "DEPLOY_KEY", domain: "app.example", description: "Saved from a request" };
    expect(contents).toEqual([
      { ...item, content: { type: "payment_card", number: "4111111111111111", expiryMonth: "12", expiryYear: "2030", name: "Mina Kim" } },
      { ...item, content: { type: "login", username: "mina", password: VALUE, authenticatorSetupKey: "JBSWY3DPEHPK3PXP" } },
    ]);
    // The request would refuse a short password after the vault took it.
    const short = makeHost({ secrets: true, vaultItems: true });
    await mount(short, { kind: "login", siteOrigin: ORIGIN, vaultChoices: [{ id: "s1", name: "Work" }] });
    ["mina", "abc"].forEach((value, index) => typeInto(document.querySelectorAll<HTMLInputElement>("[data-secret-request-card] input")[index]!, value));
    await click("[data-secret-save-toggle]");
    await submit();
    expect(short.sent).toEqual([]);
    typeInto(passwordInput(), "abcd");
    await submit();
    expect(short.sent.map((body) => body.type)).toEqual(["create_vault_item", "answer_secret_request"]);
    await mount(short, { kind: "login", siteOrigin: ORIGIN, vaultChoices: [{ id: "s1", name: "Work" }] });
    await click("[data-secret-save-toggle]");
    short.sent.length = 0;
    // A picked item is not saved again.
    await click('[data-secret-vault-choice="s1"]');
    expect([short.of("create_vault_item"), answers(short)]).toEqual([[], refAnswer("s1")]);
    await mount(makeHost({ secrets: true, vaultItems: true }), { kind: "login", vaultSkip: "vault_locked" });
    expect(sfind("save-toggle")).toBeNull();
    // A lock that arrives while saving is on keeps the switch, and nothing goes out without being saved.
    let skip = "no_secret";
    const locking = intakeHost(() => trust("local", {}, { vaultSkip: skip }), { secrets: true }, { create_secret: () => ({ ok: false, error: { reason: "vault_locked", message: "" } }) });
    await mount(locking, { siteOrigin: ORIGIN });
    await click("[data-secret-save-toggle]");
    skip = "vault_locked";
    await typeAndSubmit();
    await submit();
    expect([sfind("vault-skip")?.dataset.secretVaultSkip, sfind("save-toggle") !== null, answers(locking)]).toEqual(["vault_locked", true, []]);
    window.localStorage.clear();
    await mount(makeHost({ secrets: true, vaultItems: true }), { kind: "card", siteOrigin: ORIGIN, vaultChoices: [{ id: "s1", name: "Work" }] });
    await click('[data-secret-vault-choice="s1"]');
    expect(sfind("save-toggle")).toBeNull();
    // The command cannot name another machine.
    await mount(makeHost({ secrets: true, remoteSecrets: true, vaultItems: true }), { kind: "login" }, STUDIO);
    expect(sfind("save-toggle")).toBeNull();
  });

  it("is not offered for another machine whose vault cannot be reached", async () => {
    await mount(makeHost({ secrets: true }), undefined, STUDIO);
    expect(sfind("save-toggle")).toBeNull();
  });

  it("does not answer when saving failed", async () => {
    const host = makeHost({ secrets: true }, { create_secret: () => ({ ok: false, error: { reason: "already_exists", message: "exists" } }) });
    await mount(host);
    await click("[data-secret-save-toggle]");
    await typeAndSubmit();
    expect(answers(host)).toEqual([]);
    expect(find('[role="alert"]')?.textContent).toContain("DEPLOY_KEY");
  });

  it("keeps the value after a failed answer and does not save it twice", async () => {
    let accept = false;
    const host = makeHost({ secrets: true }, { create_secret: saved, answer_secret_request: () => ({ ok: accept }) });
    await mount(host);
    await click("[data-secret-save-toggle]");
    await typeAndSubmit();
    expect(find('[role="alert"]')?.textContent).toContain("is saved in the vault");
    expect(passwordInput()?.value).toBe(VALUE);
    accept = true;
    await submit();
    expect(host.of("create_secret")).toHaveLength(1);
    expect(answers(host)).toHaveLength(2);
    expect(sfind("receipt")).not.toBeNull();
  });
});

describe("after the answer", () => {
  it("clears the typed value", async () => {
    const token = "ghp_abcdefghij1234567890klmnop";
    const container = await mount();
    await typeAndSubmit(token);
    expect(secretRequestDrafts.read(secretRequestDraftKey(THREAD, "req_1")).secret).toBe("");
    expect(container.innerHTML).not.toContain("ghp_");
  });

  it("keeps the typed value for a quick look at another thread", async () => {
    await mount();
    type();
    await mount();
    expect(passwordInput()?.value).toBe(VALUE);
  });

  it.each([
    ["says how long a file stays (1h vs 24h)", [[trust("local", { fileTtlSeconds: 3600 }), { delivery: "file" }, "max 1 hour"], [trust("local"), { delivery: "file" }, "24 hours"]]],
    ["says securely only over a route the host confirmed", [[trust("local"), { siteOrigin: ORIGIN }, "Delivered securely to this device"], [trust("hub_web_relayed"), { siteOrigin: ORIGIN }, "Delivered to this device"]]],
  ] as const)("%s", async (_label, cases) => {
    for (const [reply, secret, text] of cases) {
      await mount(intakeHost(reply), secret);
      await typeAndSubmit();
      expect(sfind("receipt")?.textContent).toContain(text);
    }
  });

  it("leaves its receipt as a notice in the dock, which removes the card, and stays quiet after a decline", async () => {
    const add = vi.spyOn(toastManager, "add").mockReturnValue("toast");
    await mount(undefined, { siteOrigin: ORIGIN }, undefined, "dock");
    await typeAndSubmit();
    expect(add).toHaveBeenCalledExactlyOnceWith({ title: "Secret request", description: `Delivered to this device for ${ORIGIN}.` });
    add.mockClear();
    await mount(undefined, undefined, undefined, "dock");
    await clickDecline();
    expect(add).not.toHaveBeenCalled();
  });
});

describe("a child thread's request on its parent", () => {
  const child = (id: string, needsSecret: boolean) =>
    ({ id, environmentId: GOAT2_ENVIRONMENT_ID, title: "Child " + id, hasPendingApprovals: true, needsSecret }) as never;
  const banner = (children: ReadonlyArray<never>) =>
    childInputBannerItem({ childThreadInputs: children, parentAwaitingUser: false, onOpenThread: () => {} });

  it("says a secret is needed, and falls back to the general wording for a mix", () => {
    expect(banner([child("a", true)])?.title).toBe("Subagent needs a secret");
    expect(banner([child("a", true), child("b", true)])?.title).toBe("2 subagents need a secret");
    expect(banner([child("a", true), child("b", false)])?.title).toBe("2 subagents need approval");
  });
});

describe("1Password references", () => {
  const WORK = { id: "work", label: "Work", account: "team.1password.com", vault: "Dev" };
  const HOME = { id: "home", account: "my.1password.com" };
  const serving = (accounts: readonly unknown[]) =>
    makeHost({ secretProviders: true }, { secret_providers: () => ({ ok: true, value: { secretProviders: { revision: "r", accounts } } }) });

  it("start with the account's vault and name its entry", async () => {
    const host = serving([WORK]);
    await mount(host);
    expect(find("[data-one-password-help]")?.textContent).toBe("Start with op://Dev/");
    await click("[data-one-password-help] button");
    expect(cardInput()?.value).toBe("op://Dev/");
    await typeAndSubmit("op://item/field");
    expect(answers(host)).toEqual(refAnswer("op://Dev/item/field", "work"));
  });

  it("ask the machine that wants the value, and offer a choice between several accounts", async () => {
    const host = serving([HOME, WORK]);
    await mount(host, undefined, STUDIO);
    expect(host.of("secret_providers")[0]).toMatchObject({ machine: STUDIO, request: { op: "list" } });
    expect(find('[data-one-password-help] [aria-label="1Password account"]')?.textContent).toContain("home");
  });

  it("keep the old provider name on a host without accounts, and stay away from logins", async () => {
    const host = makeHost();
    await mount(host);
    expect(host.of("secret_providers")).toEqual([]);
    expect(find("[data-one-password-help]")).toBeNull();
    await typeAndSubmit("op://vault/item/field");
    expect(answers(host)).toEqual(refAnswer("op://vault/item/field", "1password"));
    const login = serving([WORK]);
    await mount(login, { kind: "login" });
    expect(login.of("secret_providers")).toEqual([]);
  });
});
