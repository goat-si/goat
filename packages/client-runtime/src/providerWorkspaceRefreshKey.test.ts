import type { ServerProvider } from "@goat2/contracts";
import * as moved from "@goat2/client/provider-workspace-refresh-key";
import { describe, expect, it } from "vite-plus/test";

import { providerWorkspaceRefreshKey } from "./providerWorkspaceRefreshKey.ts";

describe("providerWorkspaceRefreshKey (moved to @goat2/client)", () => {
  it("is @goat2/client's function under the package's old path", () => {
    expect(providerWorkspaceRefreshKey).toBe(moved.providerWorkspaceRefreshKey);
  });

  it("takes the contract's ServerProvider fields", () => {
    const provider: Pick<ServerProvider, "catalogDigest" | "installed" | "version" | "installedVersion" | "workspaceRescannedAt"> = {
      catalogDigest: "digest-1",
      installed: true,
      version: "1.0.0",
    };
    expect(providerWorkspaceRefreshKey(provider)).toBe('{"catalogDigest":"digest-1","installed":true,"version":"1.0.0"}');
  });
});
