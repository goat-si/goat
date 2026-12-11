import { describe, expect, it } from "vite-plus/test";
import type { Goat2ProviderWait } from "@goat2/contracts";
import { presentProviderWait } from "./providerWait";

const time = (iso: string) => iso.slice(11, 19);

const base: Goat2ProviderWait = {
  state: "retrying",
  runId: "run_1",
  failure: { class: "transport_error", message: "stream disconnected" },
  retry: { attempt: 2, maxAttempts: 5, retryDelayMs: 2000 },
  since: "2026-12-04T10:00:00.000Z",
  nextRetryAt: "2026-12-04T10:00:12.000Z",
  givesUpAt: "2026-12-04T10:15:12.000Z",
};

describe("presentProviderWait (phone)", () => {
  it("uses the desktop's words for a retry, silence and a wait the host gave up on", () => {
    expect(presentProviderWait(base, time)).toEqual({
      tone: "warning",
      title: "Reconnecting to the model",
      detail: "Attempt 2 of 5 · next try at 10:00:12 · gives up at 10:15:12 · stream disconnected",
      offerRecovery: false,
    });
    expect(presentProviderWait({ state: "silent", runId: "run_1", since: base.since }, time)).toEqual({
      tone: "warning",
      title: "No response from the model",
      detail: "Nothing since 10:00:00. Stop ends the turn.",
      offerRecovery: false,
    });
    expect(
      presentProviderWait(
        { ...base, state: "exhausted", failure: { class: "usage_limit", message: "The provider kept failing for 10 minutes: rate limited" } },
        time,
      ),
    ).toEqual({
      tone: "error",
      title: "Still rate limited by the provider",
      detail: "The provider kept failing for 10 minutes: rate limited",
      offerRecovery: true,
    });
    expect(presentProviderWait(undefined, time)).toBeNull();
    expect(presentProviderWait({ ...base, state: "paused" }, time)).toBeNull();
  });
});

