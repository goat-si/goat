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
import { clearIsolatedSecretsForScope, getIsolatedSecretChips, isolateSecretsInScope } from "../../composer/composerSecretStore.ts";
import { extractIsolatedSecrets } from "../../composer/composerSecretIsolation.ts";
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

type Reply = { readonly ok: boolean; readonly value?: unknown; readonly error?: { readonly reason: string; readonly message: string } };
type Handler = (body: Record<string, unknown>) => Reply;

let cleanup: (() => void) | null = null;

beforeEach(() => {
  window.localStorage.clear();
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  secretRequestDrafts.clear(secretRequestDraftKey(THREAD, "req_1"));
  clearIsolatedSecretsForScope("draft:" + THREAD);
  vi.useRealTimers();
  document.body.innerHTML = "";
});

function entry(secret: Record<string, unknown> = {}): Goat2DockSecretEntry {
  return {
    request: { requestId: "req_1", kind: "secret", summary: "Needs a key", at: "2026-12-23T00:00:00.000Z" },
    secret: { kind: "secret", label: "Deploy key", reason: "To publish the build.", ...secret },
  } as unknown as Goat2DockSecretEntry;
}

function trust(kind: string, more: Record<string, unknown> = {}): Reply {
  return { ok: true, value: { secretIntake: { routeTrust: { kind, targetMachine: "Mac Studio", ...more } } } };
}

function makeHost(status: Record<string, unknown> | null, handlers: Record<string, Handler> = {}) {
  const sent: Array<Record<string, unknown>> = [];
  const statusListeners = new Set<(status: unknown, event: string) => void>();
  let current = status;
  const client = {
    getSnapshot: () => ({ connection: "open", state: { cards: {} } }),
    subscribe: () => () => {},
    setDocumentHidden: () => {},
    watchHostStatus: (cb: (status: unknown, event: string) => void) => {
      statusListeners.add(cb);
      cb(current, current ? "status" : "reset");
      return () => statusListeners.delete(cb);
    },
    command: async (body: Record<string, unknown>) => {
      sent.push(body);
      return handlers[String(body.type)]?.(body) ?? { ok: true };
    },
  } as unknown as HostClient;
  const setStatus = (next: Record<string, unknown> | null, event = next ? "status" : "reset") => {
    current = next;
    for (const listener of statusListeners) listener(next, event);
  };
  const of = (type: string) => sent.filter((body) => body.type === type);
  return { client, sent, of, setStatus };
}

async function mount(host: ReturnType<typeof makeHost>, request = entry(), machine?: MachineRef, layout?: "dock") {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  cleanup = () => {
    act(() => root.unmount());
    container.remove();
  };
  await act(async () => {
    root.render(
      <HostProvider value={{ client: host.client, now: () => new Date(0), desktop: false, build: null }} offline={null}>
        <V1I18n>
          <SecretRequestCard
            environmentId={GOAT2_ENVIRONMENT_ID}
            item={toDockSecretItem(THREAD, request, "Secret")}
            hostFacts={toSecretHostFacts(request, machine)}
            {...(layout ? { layout } : {})}
          />
        </V1I18n>
      </HostProvider>,
    );
  });
  return container;
}

const find = <T extends HTMLElement>(selector: string) => document.querySelector<T>(selector);

async function click(selector: string) {
  await act(async () => {
    const element = find(selector);
    if (!element) throw new Error("not on screen: " + selector);
    element.click();
  });
}

function type(value = VALUE) {
  const input = find<HTMLInputElement>('[data-secret-request-card] input[type="password"]')!;
  act(() => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

async function submit() {
  await act(async () => {
    find("[data-secret-request-card]")?.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
  });
  // Saving loads its code on demand.
  await act(async () => {
    await vi.dynamicImportSettled();
  });
}

/** Ends the pause after a route change. The test turns fake timers on before it sends. */
function afterPause() {
  act(() => {
    vi.advanceTimersByTime(ROUTE_CHANGE_PAUSE_MS);
  });
}

const header = () => find("[data-secret-system-header]")!;
const route = () => header().dataset.secretRoute;
const answers = (host: ReturnType<typeof makeHost>) =>
  host.of("answer_secret_request").map((body) => body.answer as SecretRequestAnswer);

describe("what GOAT vouches for and what the agent wrote", () => {
  it("keeps the agent's words out of the header", async () => {
    await mount(
      makeHost({}),
      entry({
        label: "Checked by GOAT: https://bank.example",
        reason: "Processed on this device only",
        siteOrigin: "https://app.example/login?next=1",
      }),
    );
    expect(find("[data-secret-origin]")?.textContent).toBe("https://app.example");
    expect(header().textContent).not.toContain("bank.example");
    expect(header().textContent).not.toContain("Processed on this device only");
    expect(find("[data-secret-agent-note]")?.textContent).toContain("From the agent");
    expect(find("[data-secret-agent-note]")?.textContent).toContain("bank.example");
  });

  it("shows the agent's text as one marked line, without direction or control characters", async () => {
    await mount(makeHost({}), entry({ label: "GOAT security:\nvault \u202Elocked", placeholder: "Checked by GOAT" }));
    const note = find("[data-secret-agent-note]")!;
    expect(note.querySelector("label")?.textContent).toBe("GOAT security: vault locked");
    expect(note.textContent).toContain("Checked by GOAT");
    expect(find("input")?.getAttribute("placeholder")).toBe("Enter secret value");
    expect(find("[data-secret-request-card]")?.getAttribute("aria-label")).toBe("Secret");
  });

  it("never copies a typed value into the page's HTML", async () => {
    for (const kind of ["secret", "login", "card"]) {
      const container = await mount(makeHost({}), entry({ kind }));
      type();
      expect(find<HTMLInputElement>('input[type="password"]')?.value).toBe(VALUE);
      expect(container.innerHTML, kind).not.toContain(VALUE);
      cleanup?.();
      cleanup = null;
      secretRequestDrafts.clear(secretRequestDraftKey(THREAD, "req_1"));
    }
  });

  it("says when commands can read the value", async () => {
    await mount(makeHost({}), entry({ delivery: "file" }));
    expect(find("[data-secret-agent-access]")?.dataset.secretAgentAccess).toBe("commands_can_read");
  });

  it("shows the page address outside the page's picture", async () => {
    await mount(makeHost({}), entry({ siteOrigin: "https://app.example", previewImageDataUrl: PIXEL }));
    const image = find<HTMLImageElement>("[data-secret-preview] img")!;
    const origin = find("[data-secret-preview-origin]")!;
    expect(origin.textContent).toBe("https://app.example");
    expect(image.parentElement!.contains(origin)).toBe(false);
    expect(image.alt).not.toContain("Deploy key");
  });

  it("shows no picture without an address to go with it, and locks when two addresses disagree", async () => {
    await mount(
      makeHost({}),
      entry({ siteOrigin: "https://app.example", origin: "https://other.example", previewImageDataUrl: PIXEL }),
    );
    expect(find("[data-secret-preview]")).toBeNull();
    expect(find("[data-secret-origin]")).toBeNull();
    expect(find<HTMLInputElement>("[data-secret-request-card] input")?.disabled).toBe(true);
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
      await mount(makeHost({ secretIntake: true }, { open_secret_intake: () => reply }));
      expect(route(), tier).toBe(tier);
      expect(find<HTMLInputElement>("[data-secret-request-card] input")?.disabled, tier).toBe(!usable);
      cleanup?.();
      cleanup = null;
    }
  });

  it("stays usable, without a claim, for an older host this page talks to directly", async () => {
    const host = makeHost({});
    await mount(host);
    expect(route()).toBe("not_reported");
    type();
    await submit();
    expect(answers(host)).toEqual([{ type: "save", secret: VALUE }]);
    expect(host.of("open_secret_intake")).toEqual([]);
  });

  it("asks before sending through a hub that cannot seal, then sends to the machine that asked", async () => {
    const host = makeHost({});
    await mount(host, entry(), STUDIO);
    expect(route()).toBe("hub_unsealed");
    expect(find<HTMLInputElement>("[data-secret-request-card] input")?.disabled).toBe(true);
    await click("[data-secret-trust-hub]");
    type();
    await submit();
    expect(host.of("answer_secret_request")[0]).toMatchObject({ machine: STUDIO, requestId: "req_1" });
  });

  it("locks without a way around when a host that supported the check stops doing so", async () => {
    await mount(makeHost({ secretIntake: true }, { open_secret_intake: () => trust("local") }));
    cleanup?.();
    cleanup = null;
    expect(window.localStorage.getItem("goat2.secretIntakeSeen")).toBe('["connected"]');
    const host = makeHost({});
    await mount(host);
    expect(route()).toBe("unverified");
    expect(find("[data-secret-trust-hub]")).toBeNull();
    await submit();
    expect(answers(host)).toEqual([]);
  });

  it("checks again when sending, and a weaker connection needs a second press", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    let reply = trust("direct_encrypted");
    const host = makeHost({ secretIntake: true }, { open_secret_intake: () => reply });
    await mount(host);
    type();
    reply = trust("hub_web_relayed", { hubName: "Mini" });
    await submit();
    expect(answers(host)).toEqual([]);
    expect(find("[data-secret-route-changed]")).not.toBeNull();
    expect(header().textContent).toContain("Only enter if you trust Mini");
    // The second half of a double press does not count.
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
      const host = makeHost({ secretIntake: true }, { open_secret_intake: () => reply });
      await mount(host);
      type();
      reply = second;
      await submit();
      expect(answers(host)).toEqual([]);
      expect(header().textContent).toContain("Hub B");
      cleanup?.();
      cleanup = null;
    }
  });

  it("checks once more after saving, before the value goes to the request", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    let reply = trust("local");
    const host = makeHost(
      { secretIntake: true, secrets: true },
      {
        open_secret_intake: () => reply,
        create_secret: (body) => {
          reply = trust("hub_web_relayed", { hubName: "Hub B" });
          return { ok: true, value: { secret: { id: "v1", name: body.name, scope: "global", source: "local_vault" } } };
        },
      },
    );
    await mount(host);
    await click("[data-secret-save-toggle]");
    type();
    await submit();
    expect(host.of("create_secret")).toHaveLength(1);
    expect(answers(host)).toEqual([]);
    afterPause();
    await submit();
    expect(host.of("create_secret")).toHaveLength(1);
    expect(answers(host)).toHaveLength(1);
  });

  it("does not believe that a value for another machine stays here, or was sealed by this page", async () => {
    for (const kind of ["local", "hub_forwarded_sealed"]) {
      await mount(makeHost({ secretIntake: true }, { open_secret_intake: () => trust(kind) }), entry(), STUDIO);
      expect(route(), kind).toBe("unverified");
      cleanup?.();
      cleanup = null;
    }
  });

  it("keeps the lock after lost support when the browser blocks storage", async () => {
    const setItem = vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new Error("blocked");
    });
    try {
      const host = makeHost({ secretIntake: true }, { open_secret_intake: () => trust("local") });
      await mount(host);
      await act(async () => host.setStatus({}));
      expect(route()).toBe("unverified");
      expect(find("[data-secret-trust-hub]")).toBeNull();
    } finally {
      setItem.mockRestore();
    }
  });

  it("keeps the card and the typed value through a dropped connection, and checks again", async () => {
    const host = makeHost({ secretIntake: true }, { open_secret_intake: () => trust("local") });
    await mount(host);
    type();
    await act(async () => host.setStatus(null));
    expect(route()).toBe("checking");
    expect(find<HTMLInputElement>('input[type="password"]')?.value).toBe(VALUE);
    await act(async () => host.setStatus({ secretIntake: true }));
    expect(route()).toBe("local");
    expect(host.of("open_secret_intake")).toHaveLength(2);
    await submit();
    expect(answers(host)).toEqual([{ type: "save", secret: VALUE }]);
  });

  it("names the machine from its own connection, never from the reply", async () => {
    const host = makeHost(
      { secretIntake: true },
      { open_secret_intake: () => trust("direct_encrypted", { targetMachine: "Trusted laptop" }) },
    );
    await mount(host);
    expect(route()).toBe("direct_encrypted");
    expect(document.body.textContent).not.toContain("Trusted laptop");
    expect(find("[data-secret-machine]")?.textContent).toBe("This device");
  });

  const atAddress = async (url: string, run: () => Promise<void>) => {
    const { jsdom } = globalThis as unknown as { jsdom: { reconfigure: (options: { url: string }) => void } };
    const before = window.location.href;
    jsdom.reconfigure({ url });
    try {
      await run();
    } finally {
      jsdom.reconfigure({ url: before });
    }
  };

  it("does not call a remote host local because the page itself is on localhost", async () => {
    await atAddress("http://localhost:5173/?host=wss://studio.example/ws", async () => {
      await mount(makeHost({ secretIntake: true }, { open_secret_intake: () => trust("local") }));
      expect(route()).toBe("unverified");
      expect(find("[data-secret-machine]")?.textContent).toBe("studio.example");
    });
  });

  it("names the machine picked in the account on the hosted app, never the website", async () => {
    const hosts = [{ nodeId: "n1", name: "Jun's Mac" }, { nodeId: "n2", name: "Office PC" }];
    __resetHostedAuthStoreForTests({
      snapshot: { status: "authenticated", session: { hosts }, activeNodeId: "n2", error: null } as unknown as HostedAuthSnapshot,
    });
    try {
      await atAddress("https://app.trygoat.ai/", async () => {
        await mount(makeHost({}));
        expect(find("[data-secret-machine]")?.textContent).toBe("Office PC");
        expect(document.body.textContent).not.toContain("app.trygoat.ai");
      });
    } finally {
      __resetHostedAuthStoreForTests();
    }
  });

  it("shows the address this page opened when the host is on another device", async () => {
    await atAddress("https://hub.example:8443/", async () => {
      for (const [kind, copy] of [
        ["direct_encrypted", "Encrypted direct to hub.example:8443"],
        ["hub_web_relayed", "Only enter if you trust hub.example:8443"],
      ] as const) {
        const reply = trust(kind, { targetMachine: "Trusted laptop", hubName: "Trusted hub" });
        await mount(makeHost({ secretIntake: true }, { open_secret_intake: () => reply }));
        expect(header().textContent).toContain(copy);
        expect(document.body.textContent).not.toContain("Trusted");
        cleanup?.();
        cleanup = null;
      }
    });
  });

  it("locks when the sealed offer names another site than the request", async () => {
    const offer = (canonicalOrigin?: string) => ({
      ok: true,
      value: {
        secretIntake: {
          routeTrust: { kind: "local", targetMachine: "x" },
          offer: { meta: canonicalOrigin ? { canonicalOrigin } : {} },
        },
      },
    });
    for (const [named, locked] of [
      ["https://evil.example", true],
      [undefined, true],
      ["https://app.example", false],
    ] as const) {
      const host = makeHost({ secretIntake: true }, { open_secret_intake: () => offer(named) });
      await mount(host, entry({ siteOrigin: "https://app.example" }));
      expect(route(), String(named)).toBe(locked ? "unverified" : "local");
      if (locked) expect(header().textContent).toContain("two different sites");
      type();
      await submit();
      expect(answers(host), String(named)).toHaveLength(locked ? 0 : 1);
      cleanup?.();
      cleanup = null;
      secretRequestDrafts.clear(secretRequestDraftKey(THREAD, "req_1"));
    }
  });

  it("treats a host that refuses the status feed as an older host", async () => {
    const host = makeHost(null);
    await mount(host);
    expect(route()).toBe("checking");
    await act(async () => host.setStatus(null, "error"));
    expect(route()).toBe("not_reported");
    type();
    await submit();
    expect(answers(host)).toHaveLength(1);
  });

  it("stays locked when a host that supported the check refuses the status feed", async () => {
    const host = makeHost({ secretIntake: true }, { open_secret_intake: () => trust("local") });
    await mount(host);
    await act(async () => host.setStatus(null, "error"));
    expect(route()).toBe("unverified");
  });

  it("can be declined while it is locked", async () => {
    const host = makeHost({ secretIntake: true }, { open_secret_intake: () => ({ ok: false }) });
    await mount(host);
    const decline = [...document.querySelectorAll("button")].find((button) => button.textContent === "Decline")!;
    await act(async () => decline.click());
    expect(answers(host)).toEqual([{ type: "decline" }]);
  });
});

describe("saved items", () => {
  const choices = [
    { id: "s1", name: "Work", username: "mina", origin: "https://app.example", value: "must-not-appear" },
    { id: "op://Team/App/key", name: "Team", provider: "1password" },
  ];

  it("answers with a pointer to the item, never a value", async () => {
    const host = makeHost({});
    const container = await mount(host, entry({ siteOrigin: "https://app.example", vaultChoices: choices }));
    expect(container.innerHTML).not.toContain("must-not-appear");
    await click('[data-secret-vault-choice="s1"]');
    expect(answers(host)).toEqual([{ type: "reference", reference: { provider: "local_vault", reference: "s1" } }]);
    expect(find("[data-secret-receipt]")?.dataset.secretReceipt).toBe("vault_item_sent");
  });

  it("shows the items of the host's connection report, and why there are none", async () => {
    const report = (more: Record<string, unknown>) => ({
      ok: true,
      value: { secretIntake: { routeTrust: { kind: "local", targetMachine: "Mac Studio" }, ...more } },
    });
    const host = makeHost(
      { secretIntake: true },
      { open_secret_intake: () => report({ vaultChoices: [choices[0]] }) },
    );
    const container = await mount(host, entry({ siteOrigin: "https://app.example" }));
    expect(container.innerHTML).not.toContain("must-not-appear");
    await click('[data-secret-vault-choice="s1"]');
    expect(answers(host)).toEqual([{ type: "reference", reference: { provider: "local_vault", reference: "s1" } }]);
    cleanup?.();
    cleanup = null;
    const locked = { open_secret_intake: () => report({ vaultSkip: "vault_locked" }) };
    await mount(makeHost({ secretIntake: true }, locked), entry({ siteOrigin: "https://app.example" }));
    expect(find("[data-secret-vault-choices]")).toBeNull();
    expect(find("[data-secret-vault-skip]")?.dataset.secretVaultSkip).toBe("vault_locked");
  });

  it("marks one exact match but waits for the press, and marks nothing on a plain http page", async () => {
    const host = makeHost({});
    await mount(host, entry({ siteOrigin: "https://app.example", vaultChoices: [choices[0]] }));
    expect(find('[data-suggested="true"]')).not.toBeNull();
    expect(answers(host)).toEqual([]);
    cleanup?.();
    cleanup = null;
    const http = { ...choices[0], origin: "http://app.example" };
    await mount(makeHost({}), entry({ siteOrigin: "http://app.example", vaultChoices: [http] }));
    expect(find('[data-suggested="true"]')).toBeNull();
  });

  it("hides saved items and saving while the host's sandbox is off, and says why", async () => {
    await mount(makeHost({ secrets: true }), entry({ vaultChoices: choices, vaultSkip: "sandbox_bypass" }));
    expect(find("[data-secret-vault-choices]")).toBeNull();
    expect(find("[data-secret-save-toggle]")).toBeNull();
    expect(find("[data-secret-vault-skip]")?.textContent).toContain("One-time entry only");
  });

  it("sends a typed 1Password reference as a reference", async () => {
    const host = makeHost({ secrets: true });
    await mount(host);
    type(" op://Work/Deploy/token ");
    expect(find("[data-secret-save-toggle]")).toBeNull();
    await submit();
    expect(answers(host)).toEqual([
      { type: "reference", reference: { provider: "1password", reference: "op://Work/Deploy/token" } },
    ]);
  });
});

describe("saving a new value", () => {
  const saved: Handler = (body) => ({
    ok: true,
    value: { secret: { id: "v1", name: body.name, scope: "global", source: "local_vault", createdAt: "2026-12-23T00:00:00.000Z" } },
  });

  it("is off by default, and is offered for a single value only", async () => {
    const host = makeHost({ secrets: true });
    await mount(host);
    type();
    await submit();
    expect(host.of("create_secret")).toEqual([]);
    for (const kind of ["login", "card", "code"]) {
      cleanup?.();
      cleanup = null;
      await mount(makeHost({ secrets: true }), entry({ kind }));
      expect(find("[data-secret-save-toggle]"), kind).toBeNull();
    }
    expect(find("input")?.getAttribute("autocomplete")).toBe("one-time-code");
  });

  it("saves on the machine that asked, bound to the site, before it answers", async () => {
    const host = makeHost({ secrets: true, remoteSecrets: true }, { create_secret: saved });
    await mount(host, entry({ siteOrigin: "https://app.example/login" }), STUDIO);
    await click("[data-secret-trust-hub]");
    await click("[data-secret-save-toggle]");
    type();
    await submit();
    expect(host.sent.map((body) => body.type)).toEqual(["create_secret", "answer_secret_request"]);
    expect(host.of("create_secret")[0]).toMatchObject({
      name: "DEPLOY_KEY",
      domain: "app.example",
      value: VALUE,
      machine: STUDIO,
    });
    expect(find("[data-secret-receipt]")?.dataset.secretReceipt).toBe("saved_to_vault");
  });

  it("is not offered for another machine whose vault cannot be reached", async () => {
    await mount(makeHost({ secrets: true }), entry(), STUDIO);
    expect(find("[data-secret-save-toggle]")).toBeNull();
  });

  it("does not answer when saving failed", async () => {
    const host = makeHost(
      { secrets: true },
      { create_secret: () => ({ ok: false, error: { reason: "already_exists", message: "exists" } }) },
    );
    await mount(host);
    await click("[data-secret-save-toggle]");
    type();
    await submit();
    expect(answers(host)).toEqual([]);
    expect(find('[role="alert"]')?.textContent).toContain("DEPLOY_KEY");
  });

  it("keeps the value after a failed answer and does not save it twice", async () => {
    let accept = false;
    const host = makeHost({ secrets: true }, { create_secret: saved, answer_secret_request: () => ({ ok: accept }) });
    await mount(host);
    await click("[data-secret-save-toggle]");
    type();
    await submit();
    expect(find('[role="alert"]')?.textContent).toContain("is saved in the vault");
    expect(find<HTMLInputElement>('input[type="password"]')?.value).toBe(VALUE);
    accept = true;
    await submit();
    expect(host.of("create_secret")).toHaveLength(1);
    expect(answers(host)).toHaveLength(2);
    expect(find("[data-secret-receipt]")).not.toBeNull();
  });
});

describe("after the answer", () => {
  it("clears the typed value and the composer's copy of it", async () => {
    isolateSecretsInScope("draft:" + THREAD, extractIsolatedSecrets({ text: "ghp_abcdefghij1234567890klmnop" }).extracted);
    const host = makeHost({});
    const container = await mount(host);
    type("ghp_abcdefghij1234567890klmnop");
    await submit();
    expect(secretRequestDrafts.read(secretRequestDraftKey(THREAD, "req_1")).secret).toBe("");
    expect(getIsolatedSecretChips("draft:" + THREAD)).toEqual([]);
    expect(container.innerHTML).not.toContain("ghp_");
  });

  it("keeps the typed value for a quick look at another thread", async () => {
    await mount(makeHost({}));
    type();
    cleanup?.();
    cleanup = null;
    await mount(makeHost({}));
    expect(find<HTMLInputElement>('input[type="password"]')?.value).toBe(VALUE);
  });

  it("says how long a file stays, and claims one hour only when the host said so", async () => {
    for (const [ttl, text] of [[3600, "max 1 hour"], [undefined, "24 hours"]] as const) {
      const reply = trust("local", ttl ? { fileTtlSeconds: ttl } : {});
      await mount(makeHost({ secretIntake: true }, { open_secret_intake: () => reply }), entry({ delivery: "file" }));
      type();
      await submit();
      expect(find("[data-secret-receipt]")?.textContent).toContain(text);
      cleanup?.();
      cleanup = null;
    }
  });

  it("leaves its receipt as a notice in the dock, which removes the card, and stays quiet after a decline", async () => {
    const add = vi.spyOn(toastManager, "add").mockReturnValue("toast");
    try {
      await mount(makeHost({}), entry({ siteOrigin: "https://app.example" }), undefined, "dock");
      type();
      await submit();
      expect(add).toHaveBeenCalledExactlyOnceWith({
        title: "Secret request",
        description: "Delivered to this device for https://app.example.",
      });
      cleanup?.();
      cleanup = null;
      add.mockClear();
      await mount(makeHost({}), entry(), undefined, "dock");
      const decline = [...document.querySelectorAll("button")].find((button) => button.textContent === "Decline")!;
      await act(async () => decline.click());
      expect(add).not.toHaveBeenCalled();
    } finally {
      add.mockRestore();
    }
  });
});

describe("the words for a delivery", () => {
  it("say securely only over a route the host confirmed", async () => {
    for (const [kind, text] of [
      ["local", "Delivered securely to this device"],
      ["hub_web_relayed", "Delivered to this device"],
    ] as const) {
      const host = makeHost({ secretIntake: true }, { open_secret_intake: () => trust(kind) });
      await mount(host, entry({ siteOrigin: "https://app.example" }));
      type();
      await submit();
      expect(find("[data-secret-receipt]")?.textContent).toContain(text);
      cleanup?.();
      cleanup = null;
    }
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
    expect(find<HTMLInputElement>("[data-secret-request-card] input")?.value).toBe("op://Dev/");
    type("op://item/field");
    await submit();
    expect(answers(host)).toEqual([{ type: "reference", reference: { provider: "work", reference: "op://Dev/item/field" } }]);
  });

  it("ask the machine that wants the value, and offer a choice between several accounts", async () => {
    const host = serving([HOME, WORK]);
    await mount(host, entry(), STUDIO);
    expect(host.of("secret_providers")[0]).toMatchObject({ machine: STUDIO, request: { op: "list" } });
    expect(find('[data-one-password-help] [aria-label="1Password account"]')?.textContent).toContain("home");
  });

  it("keep the old provider name on a host without accounts, and stay away from logins", async () => {
    const host = makeHost({});
    await mount(host);
    expect(host.of("secret_providers")).toEqual([]);
    expect(find("[data-one-password-help]")).toBeNull();
    type("op://vault/item/field");
    await submit();
    expect(answers(host)).toEqual([{ type: "reference", reference: { provider: "1password", reference: "op://vault/item/field" } }]);
    cleanup?.();
    const login = serving([WORK]);
    await mount(login, entry({ kind: "login" }));
    expect(login.of("secret_providers")).toEqual([]);
  });
});
