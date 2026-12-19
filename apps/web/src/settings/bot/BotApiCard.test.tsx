// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { BotApiAttemptView, BotApiKeyStatus, BotApiOp, BotApiResult } from "@goat2/contracts-rs";
import { HostProvider } from "../../host/HostProvider.tsx";
import { HostClient } from "../../host/client.ts";
import { FakeHost } from "../../host/fakeHost.ts";
import { demoWorld } from "../../host/demoWorld.ts";
import { memoryStorage } from "../../host/outbox.ts";
import { setWebLocaleForTest } from "../../i18n/index.ts";
import { BotApiHostError, type BotApiHostPort } from "../botApiHostAdapter.ts";
import { BotApiCard } from "./BotApiCard.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const NOW = "2026-12-18T10:00:00.000Z";
let cleanup: (() => void) | null = null;
let originalClipboard: PropertyDescriptor | undefined;

function status(patch: Partial<BotApiKeyStatus> = {}): BotApiKeyStatus {
  return {
    botId: "main",
    enabled: true,
    keyId: "key-1",
    keyHint: "gbak_AbCd",
    keyGeneration: 1,
    actsAsOwner: false,
    permissionVersion: 1,
    issuedAt: NOW,
    path: "/v1/bots/main/messages",
    ...patch,
  };
}

function portWith(
  initial: BotApiKeyStatus,
  initialAttempts: readonly BotApiAttemptView[] = [],
  writeError?: { readonly op: BotApiOp["op"]; readonly message: string; readonly reason?: string },
): BotApiHostPort & { readonly run: ReturnType<typeof vi.fn> } {
  let current = { ...initial };
  const run = vi.fn(async (request: BotApiOp): Promise<BotApiResult> => {
    if (writeError?.op === request.op) {
      throw new BotApiHostError(writeError.message, writeError.reason ?? "local_ui_only");
    }
    switch (request.op) {
      case "status": return { kind: "status", status: { ...current } };
      case "list_attempts": return { kind: "attempts", botId: request.botId, attempts: initialAttempts.map((row) => ({ ...row })) };
      case "enable":
      case "rotate_key": {
        const generation = current.keyGeneration + 1;
        current = {
          ...current,
          enabled: true,
          keyId: `key-${generation}`,
          keyHint: "gbak_NewK",
          keyGeneration: generation,
          actsAsOwner: false,
          permissionVersion: current.permissionVersion + 1,
          issuedAt: NOW,
        };
        return { kind: "key_issued", status: { ...current }, key: `gbak_NewKey_${generation}_secret` };
      }
      case "disable":
        current = { ...status({ keyGeneration: current.keyGeneration }), enabled: false, actsAsOwner: false };
        delete current.keyId;
        delete current.keyHint;
        delete current.issuedAt;
        return { kind: "status", status: { ...current } };
      case "set_acts_as_owner":
        current = { ...current, actsAsOwner: request.actsAsOwner, permissionVersion: current.permissionVersion + 1 };
        return { kind: "status", status: { ...current } };
    }
  });
  return { run };
}

async function flush(times = 6) {
  for (let i = 0; i < times; i++) {
    await act(async () => {
      // discipline-allow: test-fixed-sleep 0ms macrotask turn flush for FakeHost + React act()
      await new Promise((resolve) => setTimeout(resolve, 0));
    });
  }
}

function mount(options: {
  readonly fake?: FakeHost;
  readonly editable?: boolean;
  readonly host?: BotApiHostPort;
} = {}) {
  const fake = options.fake ?? new FakeHost(demoWorld(), { connect: "open", latency: 0, now: () => NOW });
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(
    <HostProvider value={{ client, now: () => new Date(NOW), desktop: false, build: null }}>
      <BotApiCard botId="main" editable={options.editable ?? true} host={options.host} />
    </HostProvider>,
  ));
  cleanup = () => { act(() => root.unmount()); host.remove(); };
  return { fake, client, host };
}

function button(root: ParentNode, label: string): HTMLButtonElement {
  const found = [...root.querySelectorAll<HTMLButtonElement>("button")].find(
    (candidate) => (candidate.getAttribute("aria-label") ?? candidate.textContent?.trim()) === label,
  );
  if (!found) throw new Error(`Button not found: ${label}. Rendered content: ${root.textContent ?? ""}`);
  return found;
}

async function click(target: HTMLElement) {
  await act(async () => { target.click(); });
  await flush();
}

/** Waits (bounded) until the card has read the bot API status. */
async function settled(root: HTMLElement) {
  for (let i = 0; i < 100; i++) {
    if (root.querySelector("[data-bot-api-off], [data-bot-api-enabled]")) return;
    await flush(1);
  }
  throw new Error(`The card did not load: ${root.textContent ?? ""}`);
}

async function enableAndDismiss(host: HTMLElement) {
  await click(button(host, "Enable"));
  expect(host.querySelector("[data-bot-api-key]")).not.toBeNull();
  await click(button(host, "Done"));
}

beforeEach(() => {
  document.body.innerHTML = "";
  window.localStorage.clear();
  setWebLocaleForTest("en");
  originalClipboard = Object.getOwnPropertyDescriptor(navigator, "clipboard");
  Object.defineProperty(navigator, "clipboard", {
    configurable: true,
    value: { writeText: vi.fn().mockResolvedValue(undefined) },
  });
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  if (originalClipboard) Object.defineProperty(navigator, "clipboard", originalClipboard);
  else Reflect.deleteProperty(navigator, "clipboard");
  setWebLocaleForTest(null);
  vi.restoreAllMocks();
});

describe("BotApiCard", () => {
  it("starts off and enable reveals a copyable key and curl example once", async () => {
    const { fake, host } = mount();
    await settled(host);
    expect(host.querySelector("[data-bot-api-off]")?.textContent).toContain("Off");
    expect(host.querySelector("[data-bot-api-key]")).toBeNull();

    await click(button(host, "Enable"));
    const key = host.querySelector("[data-bot-api-key]")?.textContent ?? "";
    expect(key).toMatch(/^gbak_/);
    expect(host.querySelector("[data-bot-api-key-reveal]")?.textContent).toContain("will not be shown again");
    const curl = host.querySelector("[data-bot-api-curl]")?.textContent ?? "";
    expect(curl).toContain(`${window.location.origin}/v1/bots/main/messages`);
    expect(curl).toContain(`Authorization: Bearer ${key}`);
    expect(curl).toContain("Content-Type: application/json");
    expect(curl).toContain('{"message":"Hello"}');
    expect(fake.received.filter((frame) => frame.type === "bot_api")).toMatchObject([
      { request: { op: "status", botId: "main" } },
      { request: { op: "enable", botId: "main" } },
    ]);

    await click(button(host, "Copy key"));
    expect(navigator.clipboard.writeText).toHaveBeenCalledWith(key);
    await click(button(host, "Copy curl example"));
    expect(navigator.clipboard.writeText).toHaveBeenCalledWith(curl);

    await click(button(host, "Done"));
    expect(host.querySelector("[data-bot-api-key-reveal]")).toBeNull();
    expect(host.textContent).not.toContain(key);
    expect(JSON.stringify(window.localStorage)).not.toContain(key);
    expect(host.querySelector("[data-bot-api-enabled]")?.textContent).toContain("Key generation 1");
  });

  it("does not recover a dismissed key after leaving and remounting", async () => {
    const first = mount();
    await settled(first.host);
    await click(button(first.host, "Enable"));
    const key = first.host.querySelector("[data-bot-api-key]")?.textContent ?? "";
    cleanup?.();
    cleanup = null;

    const second = mount({ fake: first.fake });
    await settled(second.host);
    expect(second.host.querySelector("[data-bot-api-enabled]")).not.toBeNull();
    expect(second.host.querySelector("[data-bot-api-key]")).toBeNull();
    expect(second.host.textContent).not.toContain(key);
    expect(second.fake.received.filter((frame) => frame.type === "bot_api").at(-1)).toMatchObject({
      request: { op: "status" },
    });
  });

  it("confirms rotation and disable before writing", async () => {
    const { fake, host } = mount();
    await settled(host);
    await enableAndDismiss(host);

    await click(button(host, "Rotate key"));
    expect(host.querySelector('[data-bot-api-confirm="rotate"]')).not.toBeNull();
    expect(fake.received.some((frame) => frame.type === "bot_api" && frame.request.op === "rotate_key")).toBe(false);
    const rotate = host.querySelector<HTMLElement>('[data-bot-api-confirm="rotate"]')!;
    await click(button(rotate, "Rotate key"));
    expect(host.querySelector("[data-bot-api-enabled]")?.textContent).toContain("Key generation 2");
    expect(host.querySelector("[data-bot-api-key]")?.textContent).toContain("_2_");
    await click(button(host, "Done"));

    await click(button(host, "Turn off"));
    expect(fake.received.some((frame) => frame.type === "bot_api" && frame.request.op === "disable")).toBe(false);
    const disable = host.querySelector<HTMLElement>('[data-bot-api-confirm="disable"]')!;
    await click(button(disable, "Turn off"));
    expect(host.querySelector("[data-bot-api-off]")).not.toBeNull();
    expect(host.querySelector("[data-bot-api-enabled]")).toBeNull();
  });

  it("warns before enabling owner access and allows turning it back off", async () => {
    const { fake, host } = mount();
    await settled(host);
    await enableAndDismiss(host);
    const toggle = () => host.querySelector<HTMLButtonElement>('button[role="switch"][aria-label="Act as owner"]')!;

    toggle().focus();
    await click(toggle());
    const dialog = document.querySelector<HTMLElement>("[data-bot-api-owner-dialog]")!;
    expect(document.activeElement?.textContent).toBe("Cancel");
    expect(dialog.textContent).toContain("using the bot's tools");
    expect(dialog.textContent).toContain("Approval requests still need you in GOAT");
    expect(fake.received.some((frame) => frame.type === "bot_api" && frame.request.op === "set_acts_as_owner")).toBe(false);
    await click(button(dialog, "Cancel"));
    expect(document.querySelector("[data-bot-api-owner-dialog]")).toBeNull();
    expect(document.activeElement).toBe(toggle());

    await click(toggle());
    await click(button(document.querySelector<HTMLElement>("[data-bot-api-owner-dialog]")!, "Turn on owner access"));
    expect(fake.received.filter((frame) => frame.type === "bot_api" && frame.request.op === "set_acts_as_owner")).toMatchObject([
      { request: { actsAsOwner: true } },
    ]);
    expect(toggle().getAttribute("aria-checked")).toBe("true");
    expect(host.textContent).toContain("Owner access on");

    await click(toggle());
    expect(document.querySelector("[data-bot-api-owner-dialog]")).toBeNull();
    expect(toggle().getAttribute("aria-checked")).toBe("false");
  });

  it("shows owner state and disables every write for a read-only viewer", async () => {
    const port = portWith(status({ actsAsOwner: true }));
    const { host } = mount({ host: port, editable: false });
    await settled(host);
    expect(host.textContent).toContain("Owner access on");
    expect(host.querySelector("[data-bot-api-readonly]")?.textContent).toBe("Read only");
    expect(button(host, "Rotate key").disabled).toBe(true);
    expect(button(host, "Turn off").disabled).toBe(true);
    expect(host.querySelector<HTMLButtonElement>('button[role="switch"][aria-label="Act as owner"]')?.disabled).toBe(true);
    await click(button(host, "Details"));
    expect(port.run).toHaveBeenCalledWith({ op: "list_attempts", botId: "main" });
  });

  it("renders newest-first attempts with status, owner badge, merged count and redacted preview", async () => {
    const attempts: BotApiAttemptView[] = [
      {
        at: "2026-12-18T10:05:00Z", firstAt: "2026-12-18T10:01:00Z", status: 202,
        code: "working", asOwner: true, thread: "api-thread", preview: "Redacted request preview", count: 3,
      },
      {
        at: "2026-12-18T09:00:00Z", firstAt: "2026-12-18T09:00:00Z", status: 401,
        code: "unauthorized", asOwner: false, reason: "The key was refused.", count: 1,
      },
    ];
    const { host } = mount({ host: portWith(status(), attempts) });
    await settled(host);
    await click(button(host, "Details"));
    const rows = [...host.querySelectorAll<HTMLElement>("[data-bot-api-attempt]")];
    expect(rows).toHaveLength(2);
    expect(rows[0]?.textContent).toContain("202 · Working");
    expect(rows[0]?.querySelector("[data-bot-api-attempt-owner]")?.textContent).toBe("As owner");
    expect(rows[0]?.textContent).toContain("3 calls merged");
    expect(rows[0]?.querySelector("[data-bot-api-attempt-preview]")?.textContent).toBe("Redacted request preview");
    expect(rows[1]?.textContent).toContain("401 · Unauthorized");
    expect(rows[1]?.textContent).toContain("The key was refused.");
  });

  it("shows the audit empty state", async () => {
    const { host } = mount({ host: portWith(status()) });
    await settled(host);
    await click(button(host, "Details"));
    expect(host.querySelector("[data-bot-api-audit]")?.textContent).toContain("No external API calls recorded yet.");
  });

  it("keeps the current state visible and becomes read-only after a local-UI refusal", async () => {
    const port = portWith(status(), [], {
      op: "rotate_key",
      reason: "local_ui_only",
      message: "This write is available only in the local app.",
    });
    const { host } = mount({ host: port });
    await settled(host);
    await click(button(host, "Rotate key"));
    await click(button(host.querySelector<HTMLElement>('[data-bot-api-confirm="rotate"]')!, "Rotate key"));
    expect(host.querySelector('[role="alert"]')?.textContent).toContain("available only in the local app");
    expect(host.querySelector("[data-bot-api-enabled]")?.textContent).toContain("gbak_AbCd");
    expect(host.querySelector("[data-bot-api-readonly]")?.textContent).toBe("Read only");
    expect(button(host, "Turn off").disabled).toBe(true);
    expect(host.querySelector("[data-bot-api-key]")).toBeNull();
  });
});
