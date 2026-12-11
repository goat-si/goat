import { Goat2PenConnectionTarget } from "@goat2/client-runtime/connection";
import { EnvironmentId } from "@goat2/contracts";
import { describe, expect, it, vi } from "vite-plus/test";

vi.mock("../../connection/environment-owned-data-cleanup", () => ({
  layerEnvironmentOwnedDataCleanup: {},
}));
vi.mock("../../connection/penHttpTunnel", () => ({
  PEN_HTTP_HOST: "pen.invalid",
  penAwareFetch: vi.fn(),
}));
vi.mock("../../lib/runtime", () => ({
  runtime: { runPromise: vi.fn(async () => undefined) },
}));

import {
  DELETE_ACCOUNT_CONFIRM_PHRASE,
  deleteMobileAccount,
  fetchMobileAccountStatus,
  logoutMobileAccount,
  maskMobileAccountId,
  parseMobileAccountStatus,
  unbindMobileAccount,
  type PenFetchFn,
} from "./goat2AccountClient";

const FAKE_TARGET = new Goat2PenConnectionTarget({
  environmentId: EnvironmentId.make("pen-test-1"),
  label: "Mac Studio",
  connectionId: "pen-test-1",
  nodeId: "node_test_1",
  noisePub: "noise_pub_1",
  phoneKeyRef: "key_1",
  relays: ["wss://relay.trygoat.ai"],
});

function mockPenFetch(handler: (url: string, init?: RequestInit) => Response): PenFetchFn {
  return vi.fn(async (input, init) => handler(String(input), init)) as unknown as PenFetchFn;
}

describe("goat2AccountClient (Mobile Account Management & Deletion)", () => {
  it("masks long account IDs and parses signed-in, deleting, and hold status cleanly", () => {
    expect(maskMobileAccountId("acct_c7c1db28c7e8800027425fdb")).toBe("acct_••••5fdb");
    expect(maskMobileAccountId("acct_short")).toBe("acct_short");

    const signedIn = parseMobileAccountStatus({
      authenticated: true,
      status: "signed_in",
      account: {
        accountId: "acct_1234567890",
        email: "jun@trygoat.ai",
        displayName: "Jun",
        provider: "google",
      },
      earlyAccess: { status: "earlyAccess", relayAllowed: true, tier: "ultra", maxHosts: 100 },
      meshBound: true,
      deletionPending: false,
      deletionHold: false,
      activeRunsCount: 3,
      pushDevicesCount: 2,
    });
    expect(signedIn?.authenticated).toBe(true);
    expect(signedIn?.meshBound).toBe(true);
    expect(signedIn?.activeRunsCount).toBe(3);
    expect(signedIn?.earlyAccess?.tier).toBe("ultra");

    const deleting = parseMobileAccountStatus({
      authenticated: false,
      status: "deleting",
      meshBound: true,
      deletionPending: true,
      pendingDeletionAccountId: "acct_1234567890",
      pendingDeletionEmail: "jun@trygoat.ai",
      deletionHold: true,
    });
    expect(deleting?.status).toBe("deleting");
    expect(deleting?.authenticated).toBe(false);
    expect(deleting?.deletionPending).toBe(true);
    expect(deleting?.pendingDeletionEmail).toBe("jun@trygoat.ai");
  });

  it("calls penAwareFetch on /api/account/{status,logout,unbind,delete} and preserves partial failure & inFlight outcomes", async () => {
    const fetchFn = mockPenFetch((url, init) => {
      if (url.endsWith("/api/account/status")) {
        return new Response(
          JSON.stringify({
            authenticated: true,
            status: "signed_in",
            account: { accountId: "acct_m1", email: "m@trygoat.ai", displayName: "M", provider: "google" },
            meshBound: true,
            deletionPending: false,
            deletionHold: false,
            activeRunsCount: 0,
            pushDevicesCount: 1,
          }),
          { status: 200 },
        );
      }
      if (url.endsWith("/api/account/logout")) {
        return new Response(
          JSON.stringify({ authenticated: false, status: "anonymous", meshBound: true, deletionPending: false }),
          { status: 200 },
        );
      }
      if (url.endsWith("/api/account/unbind")) {
        expect(JSON.parse(String(init?.body ?? "{}"))).toEqual({ confirm: true });
        return new Response(
          JSON.stringify({
            unbound: true,
            status: { authenticated: false, status: "anonymous", meshBound: false, deletionPending: false },
          }),
          { status: 200 },
        );
      }
      if (url.endsWith("/api/account/delete")) {
        const body = JSON.parse(String(init?.body ?? "{}")) as Record<string, unknown>;
        if (body.confirmEmail === "pending@trygoat.ai") {
          return new Response(
            JSON.stringify({
              deleted: false,
              completed: false,
              deletionPending: true,
              error: "account_deletion_incomplete",
              message: "Remote service unreachable",
              steps: [{ step: "delete_remote_account", status: "failed", detail: "offline" }],
              partialWarnings: [{ step: "delete_remote_account", status: "failed", detail: "offline" }],
              status: { authenticated: false, status: "deleting", deletionPending: true, meshBound: true },
            }),
            { status: 502 },
          );
        }
        if (body.confirmEmail === "timeout@trygoat.ai") {
          return new Response(
            JSON.stringify({ error: "account_deletion_timeout", inFlight: true, message: "Still running" }),
            { status: 504 },
          );
        }
        return new Response(
          JSON.stringify({
            deleted: true,
            completed: true,
            deletionPending: false,
            steps: [{ step: "delete_remote_account", status: "ok" }],
            partialWarnings: [],
            status: { authenticated: false, status: "anonymous", deletionPending: false, deletionHold: true },
          }),
          { status: 200 },
        );
      }
      return new Response("{}", { status: 404 });
    });

    const st = await fetchMobileAccountStatus(FAKE_TARGET, fetchFn);
    expect(st.authenticated).toBe(true);

    const out = await logoutMobileAccount(FAKE_TARGET, fetchFn);
    expect(out.authenticated).toBe(false);
    expect(out.meshBound).toBe(true);

    const unbound = await unbindMobileAccount(FAKE_TARGET, fetchFn);
    expect(unbound.meshBound).toBe(false);

    const pending = await deleteMobileAccount(
      FAKE_TARGET,
      { confirmPhrase: DELETE_ACCOUNT_CONFIRM_PHRASE, confirmEmail: "pending@trygoat.ai" },
      fetchFn,
    );
    expect(pending.deleted).toBe(false);
    expect(pending.deletionPending).toBe(true);
    expect(pending.steps[0]?.status).toBe("failed");

    const timedOut = await deleteMobileAccount(
      FAKE_TARGET,
      { confirmPhrase: DELETE_ACCOUNT_CONFIRM_PHRASE, confirmEmail: "timeout@trygoat.ai" },
      fetchFn,
    );
    expect(timedOut.deleted).toBe(false);
    expect(timedOut.inFlight).toBe(true);

    const deleted = await deleteMobileAccount(
      FAKE_TARGET,
      { confirmPhrase: DELETE_ACCOUNT_CONFIRM_PHRASE, confirmEmail: "m@trygoat.ai" },
      fetchFn,
    );
    expect(deleted.deleted).toBe(true);
    expect(deleted.status?.deletionHold).toBe(true);
  });
});
