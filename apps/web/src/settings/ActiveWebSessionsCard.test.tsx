// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { TemporaryWebSessionAlert } from "@goat2/contracts-rs";
import { webSessionsStore } from "../auth/webSessionsStore.ts";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { phoneSignKeyBindsStore } from "../onboarding/phoneSignKeyBindsStore.ts";
import { ActiveWebSessionsCard } from "./ActiveWebSessionsCard.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];

async function settle(): Promise<void> {
  for (let i = 0; i < 6; i += 1) {
    await act(async () => {
      // discipline-allow: test-fixed-sleep microtask/macrotask drain for store fetches
      await new Promise((resolve) => setTimeout(resolve, 0));
    });
  }
}

beforeEach(() => {
  setWebLocaleForTest("en");
  webSessionsStore.__resetForTests();
  phoneSignKeyBindsStore.__resetForTests();
});

afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
  webSessionsStore.__resetForTests();
  phoneSignKeyBindsStore.__resetForTests();
  document.body.innerHTML = "";
  setWebLocaleForTest(null);
  vi.restoreAllMocks();
});

function mountCard(ctx?: { readonly client: HostClient; readonly fake: FakeHost; readonly now: number }): HTMLDivElement {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root: Root = createRoot(container);
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  act(() => {
    root.render(
      ctx ? (
        <HostProvider
          value={{
            client: ctx.client,
            rawTransport: ctx.fake,
            now: () => new Date(ctx.now),
            desktop: true,
            build: null,
          }}
        >
          <ActiveWebSessionsCard />
        </HostProvider>
      ) : (
        <ActiveWebSessionsCard />
      ),
    );
  });
  return container;
}

describe("ActiveWebSessionsCard", () => {
  it("lists active temporary web sessions, supports 1-tap revoke and revoke all, and renders empty state", async () => {
    const now = Date.now();
    let activeSessions = [
      {
        sessionId: "ses_web_001",
        origin: "https://app.trygoat.ai",
        browserLabel: "Safari on macOS",
        ipRegion: "Seoul, KR",
        approverPhoneId: "pppppppppppppppppppppppppp",
        createdAt: new Date(now - 5 * 60_000).toISOString(),
        expiresAt: new Date(now + 115 * 60_000).toISOString(),
        lastActiveAt: new Date(now - 10_000).toISOString(),
        connected: true,
      },
      {
        sessionId: "ses_web_002",
        origin: "https://nightly.app.trygoat.ai",
        browserLabel: "Chrome on Linux",
        ipRegion: "Tokyo, JP",
        approverPhoneId: "pppppppppppppppppppppppppp",
        createdAt: new Date(now - 10 * 60_000).toISOString(),
        expiresAt: new Date(now + 110 * 60_000).toISOString(),
        lastActiveAt: new Date(now - 20_000).toISOString(),
        connected: false,
      },
    ];
    const revokePayloads: Array<Record<string, unknown>> = [];

    const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
      if (url.endsWith("/api/account/web-sessions")) {
        return new Response(JSON.stringify({ sessions: activeSessions }), { status: 200 });
      }
      if (url.endsWith("/api/account/web-sessions/revoke")) {
        const body = typeof init?.body === "string" ? (JSON.parse(init.body) as Record<string, unknown>) : {};
        revokePayloads.push(body);
        if (body.all === true) {
          activeSessions = [];
          return new Response(JSON.stringify({ revoked: true, all: true, status: "revoked" }), { status: 200 });
        }
        activeSessions = activeSessions.filter((s) => s.sessionId !== body.sessionId);
        return new Response(
          JSON.stringify({ revoked: true, sessionId: body.sessionId, status: "revoked" }),
          { status: 200 },
        );
      }
      return new Response(JSON.stringify({ requests: [] }), { status: 200 });
    });

    webSessionsStore.__resetForTests({
      config: { baseUrl: "http://127.0.0.1:4193", token: "tok" },
      fetchImpl: fetchMock as unknown as typeof fetch,
    });

    const container = mountCard();
    await settle();

    expect(container.querySelectorAll("[data-web-session-row]").length).toBe(2);
    expect(container.querySelector('[data-web-session-row="ses_web_001"]')?.textContent).toContain("Safari on macOS");
    expect(container.querySelector('[data-web-session-row="ses_web_001"]')?.textContent).toContain("Seoul, KR");
    expect(container.querySelector('[data-web-session-row="ses_web_001"]')?.textContent).toContain("Connected");
    expect(container.querySelector("[data-web-sessions-revoke-all]")).not.toBeNull();

    // 1-tap single revoke removes ses_web_001 and hides Revoke all (only 1 session left).
    act(() => {
      container.querySelector<HTMLButtonElement>('[data-web-session-revoke="ses_web_001"]')?.click();
    });
    await settle();

    expect(revokePayloads[0]).toEqual({ sessionId: "ses_web_001" });
    expect(container.querySelector('[data-web-session-row="ses_web_001"]')).toBeNull();
    expect(container.querySelector('[data-web-session-row="ses_web_002"]')).not.toBeNull();
    expect(container.querySelector("[data-web-sessions-revoke-all]")).toBeNull();

    // Revoking remaining session shows UX-STATE-01 empty state.
    act(() => {
      container.querySelector<HTMLButtonElement>('[data-web-session-revoke="ses_web_002"]')?.click();
    });
    await settle();
    expect(container.querySelector("[data-web-sessions-empty]")).not.toBeNull();
  });

  it("honestly surfaces pending_revoke status when Pen relay acknowledgement is deferred", async () => {
    const now = Date.now();
    const fetchMock = vi.fn(async (input: RequestInfo | URL) => {
      const url = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
      if (url.endsWith("/api/account/web-sessions")) {
        return new Response(
          JSON.stringify({
            sessions: [
              {
                sessionId: "ses_part_001",
                origin: "https://app.trygoat.ai",
                browserLabel: "Firefox on macOS",
                approverPhoneId: "pppppppppppppppppppppppppp",
                createdAt: new Date(now - 60_000).toISOString(),
                expiresAt: new Date(now + 60 * 60_000).toISOString(),
                lastActiveAt: new Date(now).toISOString(),
                connected: true,
              },
            ],
          }),
          { status: 200 },
        );
      }
      if (url.endsWith("/api/account/web-sessions/revoke")) {
        return new Response(
          JSON.stringify({
            revoked: true,
            sessionId: "ses_part_001",
            status: "pending_revoke",
            durableLocalFence: true,
            penAcknowledged: false,
          }),
          { status: 200 },
        );
      }
      return new Response(JSON.stringify({ requests: [] }), { status: 200 });
    });

    webSessionsStore.__resetForTests({
      config: { baseUrl: "http://127.0.0.1:4193", token: "tok" },
      fetchImpl: fetchMock as unknown as typeof fetch,
    });

    const container = mountCard();
    await settle();

    act(() => {
      container.querySelector<HTMLButtonElement>('[data-web-session-revoke="ses_part_001"]')?.click();
    });
    await settle();

    expect(container.querySelector('[data-web-session-row="ses_part_001"]')?.textContent).toContain("Pending revoke");
    expect(container.querySelector("[data-web-sessions-pending-revoke-notice]")).not.toBeNull();
  });

  it("displays real-time TemporaryWebSessionAlert with 1-tap Revoke now and pending phone sign-key binds", async () => {
    const now = Date.now();
    let listCalls = 0;
    const revokeCalls: Array<Record<string, unknown>> = [];
    const bindCalls: string[] = [];

    const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
      if (url.endsWith("/api/account/web-sessions")) {
        listCalls += 1;
        return new Response(JSON.stringify({ sessions: [] }), { status: 200 });
      }
      if (url.endsWith("/api/account/web-sessions/revoke")) {
        const body = typeof init?.body === "string" ? (JSON.parse(init.body) as Record<string, unknown>) : {};
        revokeCalls.push(body);
        return new Response(
          JSON.stringify({ revoked: true, sessionId: body.sessionId, status: "revoked" }),
          { status: 200 },
        );
      }
      if (url.endsWith("/api/account/phone/bind-sign-key/pending")) {
        return new Response(
          JSON.stringify({
            requests: [
              {
                bindId: "bind_settings_001",
                phoneId: "phone_001",
                phoneName: "Owner iPhone",
                noisePub: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
                signPub: "SSSSSSSS111111111111111111111111111EEEEEEEE",
                pairingGen: 7,
                createdAtMs: now,
                expiresAtMs: now + 300_000,
              },
            ],
          }),
          { status: 200 },
        );
      }
      if (url.endsWith("/api/account/phone/bind-sign-key/approve")) {
        bindCalls.push(url);
        return new Response(JSON.stringify({ bindId: "bind_settings_001", state: "bound" }), { status: 200 });
      }
      return new Response(JSON.stringify({}), { status: 200 });
    });

    webSessionsStore.__resetForTests({
      config: { baseUrl: "http://127.0.0.1:4193", token: "tok" },
      fetchImpl: fetchMock as unknown as typeof fetch,
    });
    phoneSignKeyBindsStore.__resetForTests({
      config: { baseUrl: "http://127.0.0.1:4193", token: "tok" },
      fetchImpl: fetchMock as unknown as typeof fetch,
    });

    const fake = new FakeHost(demoWorld(), { now: () => new Date(now).toISOString() });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
    const container = mountCard({ client, fake, now });
    await settle();

    const listCallsBeforeAlert = listCalls;
    const alert: TemporaryWebSessionAlert = {
      sessionId: "ses_alert_999",
      origin: "https://app.trygoat.ai",
      browserLabel: "Safari on iPadOS",
      ipRegion: "Busan, KR",
      createdAt: new Date(now).toISOString(),
      expiresAt: new Date(now + 2 * 60 * 60_000).toISOString(),
    };
    act(() => {
      webSessionsStore.pushAlert(alert);
    });
    await settle();

    expect(listCalls).toBeGreaterThan(listCallsBeforeAlert);
    const alertEl = container.querySelector('[data-web-session-alert="ses_alert_999"]');
    expect(alertEl).not.toBeNull();
    expect(alertEl?.textContent).toContain("Safari on iPadOS");
    expect(alertEl?.textContent).toContain("Busan, KR");

    // 1-tap Revoke now clears the alert and posts revoke.
    act(() => {
      container.querySelector<HTMLButtonElement>('[data-web-session-alert-revoke="ses_alert_999"]')?.click();
    });
    await settle();
    expect(revokeCalls).toContainEqual({ sessionId: "ses_alert_999" });
    expect(container.querySelector('[data-web-session-alert="ses_alert_999"]')).toBeNull();

    // Pending approval key bind row approves cleanly.
    expect(container.querySelector('[data-account-sign-key-bind="bind_settings_001"]')?.textContent).toContain(
      "Owner iPhone",
    );
    act(() => {
      container.querySelector<HTMLButtonElement>('[data-account-sign-key-approve="bind_settings_001"]')?.click();
    });
    await settle();
    expect(bindCalls.length).toBe(1);
    expect(container.querySelector('[data-account-sign-key-bind="bind_settings_001"]')).toBeNull();
  });
});
