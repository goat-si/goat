import { describe, expect, it } from "vite-plus/test";

import { resolvePenPairingDeepLink } from "./penPairingLink";

const SAMPLE_PEN_TOKEN = "AmSZrAjzDQt9kgSH358K3tzDWNIL4rEg78q4aQKBvTxH5QepV0jpfWKP04b1ens";

describe("resolvePenPairingDeepLink", () => {
  it("reconstructs dev deep-link params using the goat2-dev scheme", () => {
    expect(resolvePenPairingDeepLink(SAMPLE_PEN_TOKEN, "dev")).toEqual({
      valid: true,
      payload: `goat2-dev://pair?pen=${SAMPLE_PEN_TOKEN}`,
    });
  });

  it("reconstructs release deep-link params using the goat2 scheme", () => {
    expect(resolvePenPairingDeepLink(SAMPLE_PEN_TOKEN, "release")).toEqual({
      valid: true,
      payload: `goat2://pair?pen=${SAMPLE_PEN_TOKEN}`,
    });
  });

  it("preserves explicit full pairing URLs so cross-channel validation still triggers", () => {
    expect(resolvePenPairingDeepLink(`goat2://pair?pen=${SAMPLE_PEN_TOKEN}`, "dev")).toEqual({
      valid: true,
      payload: `goat2://pair?pen=${SAMPLE_PEN_TOKEN}`,
    });
  });
});
