import {
  CLOUD_MACHINE_ALIAS_PREFIX as CONTRACT_CLOUD_MACHINE_ALIAS_PREFIX,
  hasCloudMachineAliasPrefix as contractHasCloudMachineAliasPrefix,
} from "@goat2/contracts";
import {
  CLOUD_MACHINE_ALIAS_PREFIX,
  hasCloudMachineAliasPrefix,
} from "@goat2/client/cloud-machines";
import { describe, expect, it } from "vite-plus/test";

// @goat2/client may not import @goat2/contracts, so the few contract values its fleet helpers need
// are restated there (Cut 3C). These keep each copy equal to its contract.
describe("contract values restated in @goat2/client", () => {
  it("reserves the same Boat alias prefix, matched without regard to case", () => {
    expect(CLOUD_MACHINE_ALIAS_PREFIX).toBe(CONTRACT_CLOUD_MACHINE_ALIAS_PREFIX);
    for (const alias of ["boat-abc123", "BOAT-abc", "Boat-", "boat", "my-boat-1", "builder", ""]) {
      expect(hasCloudMachineAliasPrefix(alias)).toBe(contractHasCloudMachineAliasPrefix(alias));
    }
  });
});
