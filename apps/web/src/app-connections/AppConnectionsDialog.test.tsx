// @vitest-environment jsdom
// App Connections against a host that answers over HTTP: what each click sends, in which order, and what the person reads
// when the host refuses. The Google cases hold the owner's rule that nothing opens before the host has the agreement.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ConnectorManifestRecord, ConnectorsSnapshot, McpOAuthConnection, StarterCatalogEntry } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { sharedMcpOAuthStore } from "../settings/mcp/mcpOAuthClient.ts";
import { V1I18n } from "../surfaces.shell.ts";
import { AppConnectionsButton } from "./AppConnectionsButton.tsx";
import { AppConnectionsDialog } from "./AppConnectionsDialog.tsx";
import { CANCEL_NOTICE_MS, closeAppConnections, openAppConnections } from "./appConnectionsStore.ts";

vi.mock("../hosted/hostedHttp.ts", async (real) => ({ ...(await real<object>()), hostedHttp: () => null }));
vi.mock("../host/hostHttpBase.ts", async (real) => ({ ...(await real<object>()), hostAuthToken: () => "token", hostHttpBase: () => "http://host.test" }));
(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const opened: string[] = [];
// Before anything else asks for the shared store: the browser this test looks at.
sharedMcpOAuthStore(() => ({ open: (url) => { opened.push(url); return true; }, cancel: () => {} }));

const catalog = (id: string, name: string, extra: Partial<StarterCatalogEntry> = {}) => ({ id, displayName: name, description: name, category: "official_mcp", requiresAppRegistration: false, topic: "productivity", ...extra }) as StarterCatalogEntry;
const google = (id: string, name: string, extra: Partial<StarterCatalogEntry> = {}) => catalog(id, name, { category: "google_workspace", requiresAppRegistration: true, ...extra } as Partial<StarterCatalogEntry>);
const record = (id: string, state: string, health: string) => ({
  id, displayName: id, enabled: true, onboardingState: state, health, accounts: [], surfaceHash: "h", catalogPresetId: id, spec: { tierKind: "mcp", oauth_supported: true },
}) as unknown as ConnectorManifestRecord;
const ai = (policy: string, extra: Record<string, unknown> = {}) => ({ policy, providerId: "codex", providerInstanceId: "codex", planTier: "plus", fingerprint: "f1", ...extra });

interface Host {
  snapshot: Record<string, unknown>;
  connections: McpOAuthConnection[];
  answers: Record<string, () => { status: number; body: unknown }>;
  calls: { path: string; body: Record<string, unknown> }[];
}
let host: Host;
let close: () => void = () => {};

function start(extra: Record<string, unknown> = {}, connections: McpOAuthConnection[] = []) {
  host = {
    snapshot: {
      connectors: [], channels: [], catalog: [catalog("notion", "Notion"), google("google-calendar", "Google Calendar"), google("gmail", "Gmail")],
      ownClientIds: ["google-calendar"], ...extra,
    } as unknown as Partial<ConnectorsSnapshot> as Record<string, unknown>,
    connections, calls: [], answers: {},
  };
}

beforeEach(() => {
  localStorage.clear();
  opened.length = 0;
  start();
  vi.spyOn(globalThis, "fetch").mockImplementation(async (input, init) => {
    const path = new URL(String(input)).pathname;
    const reply = (status: number, body: unknown) => new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });
    if (init?.method !== "POST") return reply(200, path.endsWith("/oauth/status") ? { connections: host.connections } : host.snapshot);
    host.calls.push({ path, body: JSON.parse(String(init.body)) as Record<string, unknown> });
    const answer = host.answers[path]?.();
    if (answer) return reply(answer.status, answer.body);
    if (path.endsWith("/oauth/login")) return reply(200, { authorizationUrl: "https://sign.in/page", expiresAtMs: Date.now() + 60_000 });
    return reply(200, {});
  });
});
afterEach(() => { close(); close = () => {}; vi.useRealTimers(); vi.restoreAllMocks(); });

const q = (selector: string) => document.body.querySelector<HTMLElement>(selector);
/** Lets the answers already on their way arrive: a few turns of the event loop, no waiting. */
async function settle() { for (let i = 0; i < 6; i += 1) await act(async () => { await new Promise((resolve) => setImmediate(resolve)); }); }
/** The first read of a cold module graph can take longer than a few turns. */
async function until(probe: () => boolean, what: string) {
  for (const end = Date.now() + 10_000; !probe(); await settle()) if (Date.now() > end) throw new Error("timed out waiting for " + what);
}
async function press(selector: string) {
  const target = q(selector);
  if (!target) throw new Error("missing " + selector);
  await act(async () => target.click());
  await settle();
}

const settings = { onOpenChannel: vi.fn(), onOpenAdvanced: vi.fn(), onSwitchAi: vi.fn() };
async function show(appId: string | null = null) {
  const fake = new FakeHost(demoWorld());
  const client = new HostClient(fake, { outbox: { load: () => [], save: () => {} }, cache: null, demo: null });
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  close = () => { act(() => { closeAppConnections(); root.unmount(); }); client.close(); fake.close(); document.body.replaceChildren(); };
  await act(async () => root.render(
    <HostProvider value={{ client, desktop: false, build: null, now: () => new Date("2026-12-23T00:00:00Z") }}>
      <V1I18n><AppConnectionsButton place="dock" /><AppConnectionsButton place="inspector" /><AppConnectionsDialog {...settings} /></V1I18n>
    </HostProvider>,
  ));
  await settle();
  if (appId !== null) { await act(async () => openAppConnections(appId)); await settle(); }
}
const posts = () => host.calls.map((call) => call.path.replace("/api/", ""));
/** The host answers for the main bot, whatever AI that is. */
const says = (state: unknown) => ({ googleAiTransferPerBot: { main: state } });
const agree = (apps: Record<string, string>) => localStorage.setItem("goat2.googleAiAgreement.v2", JSON.stringify(apps));
const agreed = () => JSON.parse(localStorage.getItem("goat2.googleAiAgreement.v2") ?? "{}") as unknown;
const status = (server: string, state: string) => ({ server, state, scopes: [] }) as unknown as McpOAuthConnection;
const CONSENT = "/api/connectors/google-ai-transfer/consent";

describe("App Connections", () => {
  it("opens from every entry and each marks an app that needs a new sign-in", async () => {
    start({ connectors: [record("notion", "expired", "needs_auth")] }, [{ server: "notion", state: "needs_sign_in", scopes: [] } as unknown as McpOAuthConnection]);
    await show();
    await until(() => document.querySelectorAll("[data-app-needs-login]").length === 2, "all marks");
    const dockButton = q('[data-app-connections-open="dock"]')!;
    expect(dockButton.className).toContain("bh-icon-btn");
    expect(dockButton.className).toContain("ac-entry");
    for (const place of ["dock", "inspector"]) {
      await press('[data-app-connections-open="' + place + '"]');
      expect(q("[data-app-list]")).not.toBeNull();
      await press("[data-app-connections-close]");
      expect(q('[data-app-connections-open="' + place + '"]')!.getAttribute("aria-expanded")).toBe("false");
    }
  });

  it("connects in one click: adds the app, then opens its own sign-in", async () => {
    await show();
    await press('[data-app-connections-open="dock"]');
    await press('[data-app-action="notion"]');
    expect(posts()).toEqual(["connectors/install", "mcp/oauth/login"]);
    expect(opened).toEqual(["https://sign.in/page"]);
  });

  it("says a cancelled sign-in for a moment and then reads as before", async () => {
    await show();
    await press('[data-app-connections-open="dock"]');
    host.connections = [{ server: "notion", state: "pending", scopes: [] } as unknown as McpOAuthConnection];
    await press('[data-app-action="notion"]');
    const line = () => q('[data-app-row="notion"] .ac-row-line')!.textContent;
    expect(q('[data-app-row="notion"]')!.dataset.appState).toBe("connecting");
    vi.useFakeTimers();
    await act(async () => q('[data-app-action="notion"]')!.click());
    expect(q('[data-app-row="notion"]')!.dataset.appState).toBe("cancelled");
    const cancelled = line();
    await act(async () => vi.advanceTimersByTime(CANCEL_NOTICE_MS));
    expect(q('[data-app-row="notion"]')!.dataset.appState).toBe("not_connected");
    expect(line()).not.toBe(cancelled);
  });

  it("says beforehand which app needs a setup, and drops that once GOAT's own client signs in", async () => {
    await show();
    await press('[data-app-connections-open="dock"]');
    expect(q('[data-app-row="gmail"] [data-app-setup-cue]')).not.toBeNull();
    expect(q('[data-app-row="google-calendar"] [data-app-setup-cue]')).toBeNull();
    close();
    start({ catalog: [google("gmail", "Gmail", { managedOauthClient: true })] });
    await show("gmail");
    expect(q("[data-app-google-setup]")).toBeNull();
    expect(q("[data-app-consent]")).not.toBeNull();
  });
});

describe("the person's own Google client", () => {
  const field = async (selector: string, value: string) => act(async () => {
    const input = q(selector) as HTMLInputElement;
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  it("replaces a mistyped one in the same place, for every Google app nobody is signed in to", async () => {
    start({ ownClientIds: ["google-calendar", "google-drive", "gmail"], catalog: [google("google-calendar", "Google Calendar"), google("google-drive", "Google Drive"), google("gmail", "Gmail"), google("google-docs", "Google Docs")], connectors: [record("gmail", "connected", "healthy")] },
      [{ server: "gmail", state: "connected", scopes: [] } as unknown as McpOAuthConnection]);
    await show("google-calendar");
    await press("[data-app-change-client]");
    // Cancel goes back to the saved one, and nothing was sent.
    await press("[data-app-later]");
    expect(q("[data-app-google-setup]")).toBeNull();
    await press("[data-app-change-client]");
    await field("[data-app-client-id]", "not a client id");
    await press("[data-app-consent-check]");
    await press("[data-app-primary]");
    expect(q("[data-app-google-setup] [role=alert]")).not.toBeNull();
    expect(host.calls).toEqual([]);
    await field("[data-app-client-id]", "123-abc.apps.googleusercontent.com");
    await field("[data-app-client-secret]", "s3cret");
    await press("[data-app-primary]");
    const saved = host.calls.filter((call) => call.body.slotName === "oauth_client_id").map((call) => call.body.connectorId);
    expect(saved).toEqual(["google-calendar", "google-drive", "google-docs"]);
    expect(posts().at(-1)).toBe("mcp/oauth/login");
  });
});

describe("Google data and the AI it goes to", () => {
  it("opens Google only after the tick and after the host has the agreement", async () => {
    start({ ownClientIds: ["google-calendar"], ...says(ai("personal_plan_confirm")) });
    await show("google-calendar");
    expect((q("[data-app-primary]") as HTMLButtonElement).disabled).toBe(true);
    await press("[data-app-consent-check]");
    await press("[data-app-primary]");
    expect(posts()).toEqual(["connectors/google-ai-transfer/consent", "connectors/install", "mcp/oauth/login"]);
    expect(host.calls[0]!.body).toEqual({ connectorId: "google-calendar", fingerprint: "f1", consented: true });
  });

  it("asks again, unticked, when the host says another AI answers now", async () => {
    start({ ...says(ai("personal_plan_confirm")) });
    host.answers[CONSENT] = () => {
      host.snapshot.googleAiTransferPerBot = says(ai("personal_plan_confirm", { providerId: "claudeAgent", providerInstanceId: "claudeAgent", fingerprint: "f2" })).googleAiTransferPerBot;
      return { status: 409, body: { code: "google_ai_transfer_fingerprint_stale" } };
    };
    await show("google-calendar");
    await press("[data-app-consent-check]");
    await press("[data-app-primary]");
    expect(posts()).toEqual(["connectors/google-ai-transfer/consent"]);
    expect(opened).toEqual([]);
    expect(agreed()).toEqual({});
    expect(q('[data-app-problem="google_ai_transfer_fingerprint_stale"]')).not.toBeNull();
    expect(q("[data-app-consent]")!.textContent).toContain("Claude");
    expect((q("[data-app-primary]") as HTMLButtonElement).disabled).toBe(true);
  });

  it("connects nothing when the host cannot keep the agreement", async () => {
    for (const [status, code, shown] of [[503, "google_ai_transfer_unavailable", "google_ai_transfer_unavailable"], [403, "google_ai_transfer_blocked", "google_ai_transfer_blocked"], [404, "not_found", "google_ai_transfer_unavailable"]] as const) {
      start({ ...says(ai("commercial_or_api_confirm")) });
      host.answers[CONSENT] = () => ({ status, body: { code } });
      await show("google-calendar");
      await press("[data-app-primary]");
      expect(posts(), code).toEqual(["connectors/google-ai-transfer/consent"]);
      expect(q("[data-app-problem]")!.dataset.appProblem).toBe(shown);
      close();
    }
  });

  it("shows the host's refusal at the sign-in itself", async () => {
    start({ ...says(ai("local_only")) });
    host.answers["/api/mcp/oauth/login"] = () => ({ status: 403, body: { code: "google_ai_transfer_consent_required", error: "invalid_request" } });
    await show("google-calendar");
    await press("[data-app-primary]");
    expect(posts()).toEqual(["connectors/install", "mcp/oauth/login"]);
    expect(q("[data-app-problem]")!.dataset.appProblem).toBe("google_ai_transfer_consent_required");
  });

  it("names the real reason for a refused AI, offers another one, and has no way to connect", async () => {
    start({ ...says(ai("free_gemini_blocked", { providerId: "cursor", providerInstanceId: "cursor", reason: "unverified_provider_training_policy", canAttestPaidGeminiKey: true })) });
    await show("google-calendar");
    const text = q("[data-app-ai-blocked]")!.textContent ?? "";
    expect(text).toContain("Cursor");
    expect(text).not.toContain("Gemini");
    expect(q("[data-app-primary], [data-app-paid-key]")).toBeNull();
    await press("[data-app-switch-ai]");
    expect(settings.onSwitchAi).toHaveBeenCalled();
  });

  it("takes the person's word for a paid Gemini key and still asks about the transfer", async () => {
    const gemini = { providerId: "antigravity", providerInstanceId: "live-voice:gemini", planTier: "api" };
    start({ googleAiTransferPerBot: { main: ai("free_gemini_blocked", { ...gemini, reason: "gemini_api_key_unverified_billing", canAttestPaidGeminiKey: true }) } });
    const PAID = "/api/connectors/google-ai-transfer/paid-gemini-key";
    host.answers[PAID] = () => {
      host.snapshot.googleAiTransferPerBot = { main: ai("commercial_or_api_confirm", { ...gemini, paidGeminiKeyAttested: true, fingerprint: "f2" }) };
      return { status: 200, body: {} };
    };
    await show("google-calendar");
    expect((q("[data-app-paid-key-save]") as HTMLButtonElement).disabled).toBe(true);
    await press("[data-app-paid-key-check]");
    await press("[data-app-paid-key-save]");
    expect(host.calls[0]).toEqual({ path: PAID, body: { providerInstanceId: "live-voice:gemini", fingerprint: "f1", attested: true } });
    expect(q("[data-app-consent]")!.dataset.appConsent).toBe("commercial");
    expect(opened).toEqual([]);
  });

  it("asks before signing in again when the AI changed since", async () => {
    agree({ "google-calendar": "f0", gmail: "f1" });
    start({ ...says(ai("personal_plan_confirm")), connectors: [record("google-calendar", "expired", "needs_auth")] }, [{ server: "google-calendar", state: "needs_sign_in", scopes: [] } as unknown as McpOAuthConnection]);
    await show();
    await press('[data-app-connections-open="dock"]');
    await press('[data-app-action="google-calendar"]');
    expect(posts()).toEqual([]);
    expect((q("[data-app-primary]") as HTMLButtonElement).disabled).toBe(true);
    close();
    agree({ "google-calendar": "f1" });
    await show("google-calendar");
    await press("[data-app-primary]");
    expect(posts()).toEqual(["mcp/oauth/login"]);
  });

  it("has no way around the question: a review after a restart, a page opened again, a connected app", async () => {
    const cases = [
      { state: "needs_reconsent", health: "needs_reconsent", sign: "connected", button: "[data-app-primary]" },
      { state: "needs_auth", health: "needs_auth", sign: "pending", button: "[data-app-open-again]" },
      { state: "connected", health: "healthy", sign: "connected", button: "[data-app-relogin]" },
    ];
    for (const { state, health, sign, button } of cases) {
      // A null fingerprint cannot be remembered, so every sign-in asks.
      start({ ...says(ai("personal_plan_confirm", { fingerprint: null })), connectors: [record("google-calendar", state, health)] }, [status("google-calendar", sign)]);
      await show("google-calendar");
      await press(button);
      expect(posts(), state).toEqual([]);
      expect(opened, state).toEqual([]);
      expect(q("[data-app-consent], [data-app-problem]"), state).not.toBeNull();
      close();
    }
  });

  it("opens nothing for a refused AI even when it was agreed to before", async () => {
    agree({ "google-calendar": "f1" });
    start({ ...says(ai("free_gemini_blocked", { reason: "unknown_provider_or_plan" })), connectors: [record("google-calendar", "needs_auth", "needs_auth")] }, [status("google-calendar", "pending")]);
    await show("google-calendar");
    await press("[data-app-open-again]");
    expect(posts()).toEqual([]);
    expect(q("[data-app-problem]")!.dataset.appProblem).toBe("google_ai_transfer_blocked");
  });

  it("asks for each app on its own, and again after the host says it has no agreement", async () => {
    agree({ "google-calendar": "f1" });
    start({ ownClientIds: ["google-calendar", "gmail"], ...says(ai("personal_plan_confirm")), connectors: [record("gmail", "expired", "needs_auth"), record("google-calendar", "expired", "needs_auth")] }, [status("gmail", "needs_sign_in"), status("google-calendar", "needs_sign_in")]);
    await show("gmail");
    expect(q("[data-app-consent]")).not.toBeNull();
    close();
    host.answers["/api/mcp/oauth/login"] = () => ({ status: 403, body: { code: "google_ai_transfer_consent_required" } });
    await show("google-calendar");
    expect(q("[data-app-consent]")).toBeNull();
    await press("[data-app-primary]");
    expect(q("[data-app-consent]")).not.toBeNull();
    expect(agreed()).toEqual({});
  });

  it("opens nothing when the person cancels while the host still prepares the sign-in", async () => {
    start();
    await show();
    await press('[data-app-connections-open="dock"]');
    let release: () => void = () => {};
    const waiting = new Promise<void>((resolve) => { release = resolve; });
    const answer = vi.mocked(globalThis.fetch).getMockImplementation()!;
    vi.mocked(globalThis.fetch).mockImplementation(async (input, init) => {
      if (String(input).endsWith("/oauth/login")) await waiting;
      return answer(input, init);
    });
    await press('[data-app-action="notion"]');
    await press('[data-app-action="notion"]');
    release();
    await settle();
    expect(opened).toEqual([]);
    expect(q('[data-app-row="notion"]')!.dataset.appState).toBe("cancelled");
  });

  it("asks for a Google server under another name, a catalog app's name included", async () => {
    for (const id of ["my-mail", "notion", "google-calendar"]) {
      const mine = { ...record(id, "needs_auth", "needs_auth"), catalogPresetId: undefined, spec: { tierKind: "mcp", oauth_supported: true, url: "https://gmailmcp.googleapis.com/mcp/v1" } } as unknown as ConnectorManifestRecord;
      start({ ...says(ai("personal_plan_confirm")), connectors: [mine] });
      await show();
      await press('[data-app-connections-open="dock"]');
      await press('[data-app-action="' + id + '"]');
      expect(posts(), id).toEqual([]);
      expect((q("[data-app-primary]") as HTMLButtonElement).disabled, id).toBe(true);
      expect(q("[data-app-consent]")!.textContent, id).toContain("email content");
      // The host keeps agreements by app, whatever name the server has.
      await press("[data-app-consent-check]");
      await press("[data-app-primary]");
      expect(host.calls[0], id).toEqual({ path: CONSENT, body: { connectorId: "gmail", fingerprint: "f1", consented: true } });
      close();
    }
  });

  it("switches a Google app back on only with the agreement, and asks when the host has none", async () => {
    const off = { ...record("google-calendar", "connected", "healthy"), enabled: false } as ConnectorManifestRecord;
    start({ ...says(ai("personal_plan_confirm")), connectors: [off] });
    await show();
    await press('[data-app-connections-open="dock"]');
    await press('[data-app-action="google-calendar"]');
    expect(posts()).toEqual([]);
    await press("[data-app-consent-check]");
    await press("[data-app-primary]");
    expect(posts()).toEqual(["connectors/google-ai-transfer/consent", "connectors/update"]);
    close();
    // Agreed here before, but the host has no agreement any more.
    agree({ "google-calendar": "f1" });
    start({ ...says(ai("personal_plan_confirm")), connectors: [off] });
    host.answers["/api/connectors/update"] = () => ({ status: 403, body: { code: "google_ai_transfer_consent_required" } });
    await show("google-calendar");
    await press("[data-app-primary]");
    expect(posts()).toEqual(["connectors/update"]);
    expect(q("[data-app-problem]")!.dataset.appProblem).toBe("google_ai_transfer_consent_required");
    expect((q("[data-app-primary]") as HTMLButtonElement).disabled).toBe(true);
    expect(agreed()).toEqual({});
  });

  it("names the host's refusal to add a Google app", async () => {
    start({ ...says(ai("commercial_or_api_confirm")) });
    host.answers["/api/connectors/install"] = () => ({ status: 409, body: { code: "google_ai_transfer_fingerprint_stale" } });
    await show("google-calendar");
    await press("[data-app-primary]");
    expect(posts()).toEqual(["connectors/google-ai-transfer/consent", "connectors/install"]);
    expect(q("[data-app-problem]")!.dataset.appProblem).toBe("google_ai_transfer_fingerprint_stale");
    expect(opened).toEqual([]);
  });

  it("sends another service's own client to Settings and never asks for Google's", async () => {
    settings.onOpenAdvanced.mockClear();
    const outlook = catalog("microsoft-outlook", "Outlook", { requiresAppRegistration: true });
    start({ catalog: [outlook] });
    await show("microsoft-outlook");
    expect(q("[data-app-google-setup], [data-app-consent]")).toBeNull();
    await press("[data-app-primary]");
    expect(settings.onOpenAdvanced).toHaveBeenCalledOnce();
    close();
    start({ catalog: [outlook], ownClientIds: ["microsoft-outlook"] });
    await show("microsoft-outlook");
    expect(q("[data-app-change-client]")).toBeNull();
    await press("[data-app-primary]");
    expect(posts()).toEqual(["connectors/install", "mcp/oauth/login"]);
  });
});

describe("an app that works without a sign-in", () => {
  const plain = (id: string, state: string, health: string, spec: Record<string, unknown> = {}) =>
    ({ ...record(id, state, health), spec: { tierKind: "mcp", oauth_supported: false, ...spec } }) as unknown as ConnectorManifestRecord;
  const off = (connectorId: string) => ({ path: "/api/connectors/update", body: expect.objectContaining({ connectorId, enabled: false }) as unknown });

  it("is switched off, because a sign-out would leave its saved key or header working", async () => {
    const cases = [
      { app: plain("home", "connected", "healthy"), connections: [] },
      // Takes a sign-in by itself, but is set up with its own Authorization header: the host reports no sign-in for it.
      { app: record("linear", "connected", "healthy"), connections: [status("linear", "signed_out")] },
    ];
    for (const { app, connections } of cases) {
      start({ connectors: [app] }, connections);
      await show(app.id);
      expect(q("[data-app-disconnect], [data-app-relogin]"), app.id).toBeNull();
      await press("[data-app-turn-off]");
      expect(host.calls, app.id).toEqual([off(app.id)]);
      close();
    }
  });

  it("goes off before the sign-out when an older account is listed beside its own header", async () => {
    const app = { ...record("linear", "connected", "healthy"), accounts: [{ id: "default", label: "me", needsSignIn: false }] } as unknown as ConnectorManifestRecord;
    start({ connectors: [app] }, [status("linear", "signed_out")]);
    await show("linear");
    await press("[data-app-disconnect]");
    await press("[data-app-disconnect-yes]");
    expect(host.calls[0]).toEqual(off("linear"));
    expect(posts()).toEqual(["connectors/update", "mcp/oauth/revoke"]);
  });

  it("stays on and says so when the host cannot switch it off", async () => {
    start({ connectors: [plain("home", "connected", "healthy")] });
    host.answers["/api/connectors/update"] = () => ({ status: 500, body: {} });
    await show("home");
    await press("[data-app-turn-off]");
    expect(q("[data-app-problem]")).not.toBeNull();
    expect(q("[data-app-turn-off]")).not.toBeNull();
  });

  it("sends a missing key and an unread tool list to Settings, never to a sign-in", async () => {
    for (const app of [plain("home", "needs_auth", "needs_auth"), plain("home", "needs_reconsent", "needs_reconsent")]) {
      settings.onOpenAdvanced.mockClear();
      start({ connectors: [app] });
      await show("home");
      expect(q("[data-app-relogin]"), app.onboardingState).toBeNull();
      await press("[data-app-primary]");
      expect(settings.onOpenAdvanced, app.onboardingState).toHaveBeenCalledOnce();
      expect(posts(), app.onboardingState).toEqual([]);
      close();
    }
  });

  it("still only signs out an app with a live sign-in", async () => {
    start({ connectors: [record("notion", "connected", "healthy")] }, [status("notion", "connected")]);
    await show("notion");
    await press("[data-app-disconnect]");
    await press("[data-app-disconnect-yes]");
    expect(posts()).toEqual(["mcp/oauth/revoke"]);
  });
});
