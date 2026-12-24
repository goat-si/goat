import { describe, expect, it } from "vitest";
import {
  MAX_REMOTE_VAULT_ITEMS,
  maySendRemoteVaultItem,
  mayUseRemoteVault,
  readRemoteVaultItems,
  remoteVaultFailure,
} from "./remoteVault.ts";

const SITE = "https://deploy.example";
const item = {
  itemId: "sec_1",
  label: "DEPLOY_KEY",
  canonicalOrigin: SITE,
  kind: "secret",
  hostId: "node-a",
  hostName: "Mac Studio",
  updatedAt: "2026-12-24T00:00:00Z",
  allowCrossMachineAutoTransfer: false,
};
const read = (...items: unknown[]) => readRemoteVaultItems({ remoteVault: { items } }, SITE);

describe("readRemoteVaultItems", () => {
  it("reads the name and the machine of an item", () => {
    expect(read(item)).toEqual([
      { itemId: "sec_1", label: "DEPLOY_KEY", canonicalOrigin: SITE, host: { nodeId: "node-a", name: "Mac Studio" } },
    ]);
  });

  it("drops an item with any other field, for another site or of another kind", () => {
    for (const change of [
      { value: "canary" },
      { username: "alice" },
      { ciphertext: "x" },
      { canonicalOrigin: "https://deploy.example:8443" },
      { canonicalOrigin: "https://www.deploy.example" },
      { kind: "login" },
      { hostId: "" },
      { label: 5 },
    ]) {
      expect(read({ ...item, ...change })).toEqual([]);
    }
  });

  it("reads nothing from a reply it does not know and keeps the list short", () => {
    for (const value of [undefined, null, {}, { remoteVault: null }, { remoteVault: { items: {} } }]) {
      expect(readRemoteVaultItems(value, SITE)).toEqual([]);
    }
    expect(read(...Array.from({ length: 40 }, () => item))).toHaveLength(MAX_REMOTE_VAULT_ITEMS);
  });
});

describe("what an item can be used for", () => {
  it("sends one value only, and never a login, a code, a card or a file", () => {
    const request = (kind: string, delivery?: string) => ({ kind, delivery, siteOrigin: SITE });
    expect(maySendRemoteVaultItem(request("secret"))).toBe(true);
    expect(mayUseRemoteVault(request("login"))).toBe(true);
    for (const other of [request("login"), request("code"), request("card"), request("secret", "file")]) {
      expect(maySendRemoteVaultItem(other)).toBe(false);
    }
    expect(mayUseRemoteVault({ kind: "secret", siteOrigin: null })).toBe(false);
  });
});

it("tells a missing approval from other failures", () => {
  expect(remoteVaultFailure("approve_on_vault_host")).toBe("approve_there");
  expect(remoteVaultFailure("already_answered")).toBe("request_closed");
  expect(remoteVaultFailure("unknown_outcome")).toBe("unknown");
  expect(remoteVaultFailure(undefined)).toBe("unknown");
  expect(remoteVaultFailure("peer_unreachable")).toBe("failed");
});
