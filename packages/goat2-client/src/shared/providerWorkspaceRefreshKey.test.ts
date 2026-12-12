import { describe, expect, it } from "vitest";

import { providerWorkspaceRefreshKey, type ProviderCatalogSource } from "./providerWorkspaceRefreshKey.ts";

const provider: ProviderCatalogSource = {
  catalogDigest: "digest-1",
  installed: true,
  version: "1.0.0",
  installedVersion: "1.0.1",
  workspaceRescannedAt: "2026-12-13T00:00:00.000Z",
};

describe("providerWorkspaceRefreshKey", () => {
  it("has no key without a provider", () => {
    expect(providerWorkspaceRefreshKey(undefined)).toBeUndefined();
  });

  it("keys the catalog digest, install state, versions and rescan time in a fixed order", () => {
    expect(providerWorkspaceRefreshKey(provider)).toBe(
      '{"catalogDigest":"digest-1","installed":true,"version":"1.0.0","installedVersion":"1.0.1","workspaceRescannedAt":"2026-12-13T00:00:00.000Z"}',
    );
    expect(providerWorkspaceRefreshKey({ ...provider, catalogDigest: "digest-2" })).not.toBe(providerWorkspaceRefreshKey(provider));
  });

  it("reads the install state and versions from a reply, the digest from the reply when it has one, the rescan time from the provider", () => {
    const reply: ProviderCatalogSource = { installed: false, version: null, workspaceRescannedAt: "2027-01-01T00:00:00.000Z" };
    expect(JSON.parse(providerWorkspaceRefreshKey(provider, reply) ?? "")).toEqual({
      catalogDigest: "digest-1",
      installed: false,
      version: null,
      workspaceRescannedAt: "2026-12-13T00:00:00.000Z",
    });
    expect(JSON.parse(providerWorkspaceRefreshKey(provider, { ...reply, catalogDigest: "digest-3" }) ?? "").catalogDigest).toBe("digest-3");
  });
});
