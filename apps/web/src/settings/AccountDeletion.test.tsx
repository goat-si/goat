// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { __resetCloudAccountStoreForTests } from "../auth/cloudAccountClient.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { AccountSettingsMain } from "./AccountSettingsPage.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];

beforeEach(() => {
  localStorage.clear();
  setWebLocaleForTest("en");
});

afterEach(() => {
  for (const fn of cleanups.splice(0).reverse()) fn();
  __resetCloudAccountStoreForTests({ config: null });
  localStorage.clear();
  document.body.innerHTML = "";
  setWebLocaleForTest(null);
  vi.restoreAllMocks();
});

function jsonResp(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  });
}

async function flush(): Promise<void> {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
  });
}

function setInputValue(input: HTMLInputElement, value: string): void {
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
  setter?.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

function mountLiveAccount(): HTMLDivElement {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root: Root = createRoot(container);
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  act(() => {
    root.render(<AccountSettingsMain cloudAuthEnabled={true} />);
  });
  return container;
}

const SIGNED_IN_STATUS = {
  authenticated: true,
  authGateRequired: false,
  status: "signed_in",
  loginUrl: "https://auth.trygoat.ai",
  providers: { google: "enabled", github: "disabled" },
  account: {
    accountId: "acct_c7c1db28c7e8800027425fdb",
    email: "owner@trygoat.ai",
    displayName: "Owner Kim",
    provider: "google",
  },
  earlyAccess: {
    status: "earlyAccess",
    relayAllowed: true,
    tier: "ultra",
    hostsUsed: 2,
    maxHosts: 100,
    phonesUsed: 1,
    maxPhones: null,
    allowProxy: false,
    monthlyCapBytes: null,
  },
  meshBound: true,
  deletionPending: false,
  deletionHold: false,
  activeRunsCount: 2,
  pushDevicesCount: 1,
};

describe("Account Management & Delete Account UX (Web)", () => {
  it("enforces C4 deletion confirmation gates (ack + email + DELETE ACCOUNT), shows active runs warning, and completes cleanly", async () => {
    const calls: Array<{ url: string; method: string; body?: string }> = [];
    const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      const method = init?.method ?? "GET";
      calls.push({ url, method, ...(typeof init?.body === "string" ? { body: init.body } : {}) });
      if (url.endsWith("/api/account/status")) return jsonResp(SIGNED_IN_STATUS);
      if (url.endsWith("/api/account/delete")) {
        return jsonResp({
          deleted: true,
          completed: true,
          deletionPending: false,
          message: "Your GOAT account has been permanently deleted.",
          steps: [
            { step: "freeze_admissions", status: "ok" },
            { step: "delete_remote_account", status: "ok" },
            { step: "clear_local_state", status: "ok" },
          ],
          partialWarnings: [],
          status: {
            authenticated: false,
            authGateRequired: true,
            status: "anonymous",
            loginUrl: "https://auth.trygoat.ai",
            providers: { google: "enabled", github: "disabled" },
            account: null,
            earlyAccess: null,
            meshBound: false,
            deletionPending: false,
            deletionHold: true,
            activeRunsCount: 0,
            pushDevicesCount: 0,
          },
        });
      }
      return jsonResp({ error: "not_found" }, 404);
    });

    __resetCloudAccountStoreForTests({
      config: { baseUrl: "http://127.0.0.1:4193", token: "tok" },
      fetchImpl: fetchMock as typeof fetch,
    });
    const container = mountLiveAccount();
    await flush();

    // Profile displays masked account ID, provider, and mesh bound pill.
    expect(container.querySelector("[data-account-id]")?.textContent).toBe("acct_••••5fdb");
    expect(container.querySelector("[data-account-provider]")?.textContent).toBe("Google");
    expect(container.querySelector("[data-account-danger-zone]")).not.toBeNull();

    // Open Delete Account dialog.
    const openBtn = container.querySelector<HTMLButtonElement>("[data-account-open-delete]");
    expect(openBtn).not.toBeNull();
    act(() => openBtn?.click());

    const dialog = container.querySelector("[data-account-delete-dialog]");
    expect(dialog).not.toBeNull();
    expect(dialog?.querySelector("[data-account-delete-active-runs]")?.textContent).toContain("2 active agent run");
    expect(dialog?.querySelector("[data-account-delete-impact]")?.textContent).toContain("Offline machines");
    expect(dialog?.querySelector("[data-account-delete-local-kept]")?.textContent).toContain("~/.goat2");

    const submitBtn = dialog?.querySelector<HTMLButtonElement>("[data-account-delete-submit]");
    const ackBox = dialog?.querySelector<HTMLInputElement>("[data-account-delete-ack]");
    const emailInput = dialog?.querySelector<HTMLInputElement>("[data-account-delete-email-input]");
    const phraseInput = dialog?.querySelector<HTMLInputElement>("[data-account-delete-phrase-input]");
    expect(submitBtn?.disabled).toBe(true);

    // Ack alone is not enough.
    act(() => ackBox?.click());
    expect(submitBtn?.disabled).toBe(true);

    // Wrong email stays disabled.
    act(() => {
      if (emailInput) setInputValue(emailInput, "wrong@example.com");
      if (phraseInput) setInputValue(phraseInput, "DELETE ACCOUNT");
    });
    expect(submitBtn?.disabled).toBe(true);

    // Exact phrase + matching email (case-insensitive) enables submit.
    act(() => {
      if (emailInput) setInputValue(emailInput, "OWNER@trygoat.ai");
    });
    expect(submitBtn?.disabled).toBe(false);

    act(() => submitBtn?.click());
    await flush();

    const deleteCall = calls.find((c) => c.url.endsWith("/api/account/delete"));
    expect(deleteCall).toBeDefined();
    expect(JSON.parse(deleteCall?.body ?? "{}")).toMatchObject({
      confirm: true,
      confirmPhrase: "DELETE ACCOUNT",
      confirmEmail: "OWNER@trygoat.ai",
      disconnectRelay: true,
    });

    // Clean post-deletion signed-out state with confirmation notice and deletionHold note.
    expect(container.querySelector("[data-account-delete-dialog]")).toBeNull();
    expect(container.querySelector("[data-account-deleted-notice]")?.textContent).toContain("Account deleted");
    expect(container.querySelector("[data-account-deletion-hold-note]")).not.toBeNull();
    expect(container.querySelector("[data-account-sign-in]")).not.toBeNull();
  });

  it("shows honest pending-deletion recovery card on partial remote failure and allows retry without email", async () => {
    const fetchMock = vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.endsWith("/api/account/status")) {
        return jsonResp({
          authenticated: false,
          authGateRequired: true,
          status: "deleting",
          loginUrl: "https://auth.trygoat.ai",
          providers: { google: "enabled", github: "disabled" },
          account: null,
          earlyAccess: null,
          meshBound: true,
          deletionPending: true,
          pendingDeletionAccountId: "acct_pending_1234",
          pendingDeletionEmail: "owner@trygoat.ai",
          deletionHold: true,
          activeRunsCount: 0,
          pushDevicesCount: 0,
        });
      }
      if (url.endsWith("/api/account/delete")) {
        return jsonResp({
          deleted: true,
          completed: true,
          deletionPending: false,
          steps: [{ step: "delete_remote_account", status: "ok" }],
          partialWarnings: [],
          status: {
            authenticated: false,
            authGateRequired: true,
            status: "anonymous",
            loginUrl: "https://auth.trygoat.ai",
            providers: { google: "enabled", github: "disabled" },
            account: null,
            earlyAccess: null,
            meshBound: false,
            deletionPending: false,
            deletionHold: true,
            activeRunsCount: 0,
            pushDevicesCount: 0,
          },
        });
      }
      return jsonResp({ error: "not_found" }, 404);
    });

    __resetCloudAccountStoreForTests({
      config: { baseUrl: "http://127.0.0.1:4193", token: "tok" },
      fetchImpl: fetchMock as typeof fetch,
    });
    const container = mountLiveAccount();
    await flush();

    // Pending recovery card shown, Danger Zone hidden, Sign-in button hidden while pending.
    const pendingCard = container.querySelector("[data-account-deletion-pending-card]");
    expect(pendingCard).not.toBeNull();
    expect(pendingCard?.textContent).toContain("owner@trygoat.ai");
    expect(container.querySelector("[data-account-danger-zone]")).toBeNull();
    expect(container.querySelector("[data-account-sign-in]")).toBeNull();

    // Clicking retry opens dialog in retry mode (no email input required).
    const retryBtn = pendingCard?.querySelector<HTMLButtonElement>("[data-account-retry-deletion]");
    act(() => retryBtn?.click());
    const dialog = container.querySelector("[data-account-delete-dialog]");
    expect(dialog).not.toBeNull();
    expect(dialog?.querySelector("[data-account-delete-email-input]")).toBeNull();

    const ackBox = dialog?.querySelector<HTMLInputElement>("[data-account-delete-ack]");
    const phraseInput = dialog?.querySelector<HTMLInputElement>("[data-account-delete-phrase-input]");
    const submitBtn = dialog?.querySelector<HTMLButtonElement>("[data-account-delete-submit]");
    act(() => {
      ackBox?.click();
      if (phraseInput) setInputValue(phraseInput, "DELETE ACCOUNT");
    });
    expect(submitBtn?.disabled).toBe(false);
    act(() => submitBtn?.click());
    await flush();

    expect(container.querySelector("[data-account-deletion-pending-card]")).toBeNull();
    expect(container.querySelector("[data-account-deleted-notice]")).not.toBeNull();
  });

  it("shows Finish unbinding mesh (never Delete again) when unbind failed after remote delete succeeded", async () => {
    let unbindCalled = false;
    const fetchMock = vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.endsWith("/api/account/status")) return jsonResp(SIGNED_IN_STATUS);
      if (url.endsWith("/api/account/delete")) {
        return jsonResp({
          deleted: true,
          completed: false,
          deletionPending: false,
          steps: [
            { step: "delete_remote_account", status: "ok" },
            { step: "unbind_mesh_account", status: "failed", detail: "every member must run pen 1.1" },
          ],
          partialWarnings: [
            { step: "unbind_mesh_account", status: "failed", detail: "every member must run pen 1.1" },
          ],
          status: {
            authenticated: false,
            authGateRequired: true,
            status: "anonymous",
            loginUrl: "https://auth.trygoat.ai",
            providers: { google: "enabled", github: "disabled" },
            account: null,
            earlyAccess: null,
            meshBound: true,
            deletionPending: false,
            deletionHold: true,
            activeRunsCount: 0,
            pushDevicesCount: 0,
          },
        });
      }
      if (url.endsWith("/api/account/unbind")) {
        unbindCalled = true;
        return jsonResp({
          unbound: true,
          status: {
            authenticated: false,
            authGateRequired: true,
            status: "anonymous",
            loginUrl: "https://auth.trygoat.ai",
            providers: { google: "enabled", github: "disabled" },
            account: null,
            earlyAccess: null,
            meshBound: false,
            deletionPending: false,
            deletionHold: true,
            activeRunsCount: 0,
            pushDevicesCount: 0,
          },
        });
      }
      return jsonResp({ error: "not_found" }, 404);
    });

    vi.spyOn(window, "confirm").mockReturnValue(true);
    __resetCloudAccountStoreForTests({
      config: { baseUrl: "http://127.0.0.1:4193", token: "tok" },
      fetchImpl: fetchMock as typeof fetch,
    });
    const container = mountLiveAccount();
    await flush();

    act(() => container.querySelector<HTMLButtonElement>("[data-account-open-delete]")?.click());
    const dialog = container.querySelector("[data-account-delete-dialog]");
    act(() => {
      dialog?.querySelector<HTMLInputElement>("[data-account-delete-ack]")?.click();
      const emailInput = dialog?.querySelector<HTMLInputElement>("[data-account-delete-email-input]");
      const phraseInput = dialog?.querySelector<HTMLInputElement>("[data-account-delete-phrase-input]");
      if (emailInput) setInputValue(emailInput, "owner@trygoat.ai");
      if (phraseInput) setInputValue(phraseInput, "DELETE ACCOUNT");
    });
    act(() => dialog?.querySelector<HTMLButtonElement>("[data-account-delete-submit]")?.click());
    await flush();

    expect(container.querySelector("[data-account-deleted-warnings]")?.textContent).toContain("unbind_mesh_account");
    expect(container.querySelector("[data-account-open-delete]")).toBeNull();
    const finishUnbindBtn = container.querySelector<HTMLButtonElement>("[data-account-unbind-btn]");
    expect(finishUnbindBtn?.textContent).toContain("Finish unbinding mesh");

    act(() => finishUnbindBtn?.click());
    await flush();
    expect(unbindCalled).toBe(true);
  });
});
