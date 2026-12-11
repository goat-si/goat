import { describe, expect, it } from "vitest";
import type { ProviderWait } from "@goat2/contracts-rs";
import { presentProviderWait } from "./providerWait.ts";

const time = (iso: string) => iso.slice(11, 19);

const base: ProviderWait = {
  state: "retrying",
  runId: "run_1",
  failure: { class: "transport_error", message: "stream disconnected", code: null, retryable: true },
  retry: { attempt: 2, maxAttempts: 5, retryDelayMs: 2000 },
  since: "2026-12-04T10:00:00.000Z",
  nextRetryAt: "2026-12-04T10:00:12.000Z",
  givesUpAt: "2026-12-04T10:15:12.000Z",
};

describe("presentProviderWait", () => {
  it("shows a retry's cause, attempt, next try and when the host gives up", () => {
    expect(presentProviderWait(base, time)).toEqual({
      tone: "warning",
      title: "Reconnecting to the model",
      detail: "Attempt 2 of 5 · next try at 10:00:12 · gives up at 10:15:12 · stream disconnected",
      offerRecovery: false,
    });
    const limit = presentProviderWait(
      {
        ...base,
        failure: { class: "usage_limit", message: "rate limited", code: null, retryable: true },
        retry: { attempt: 1, maxAttempts: null, retryDelayMs: null },
        nextRetryAt: undefined,
      } as unknown as ProviderWait,
      time,
    );
    expect(limit?.title).toBe("The provider is rate limiting");
    expect(limit?.detail).toBe("Attempt 1 · gives up at 10:15:12 · rate limited");
  });

  it("shows silence without a cause, and only informs", () => {
    expect(
      presentProviderWait({ state: "silent", runId: "run_1", since: "2026-12-04T10:00:00.000Z" }, time),
    ).toEqual({
      tone: "warning",
      title: "No response from the model",
      detail: "Nothing since 10:00:00. Stop ends the turn.",
      offerRecovery: false,
    });
  });

  it("offers Retry and Change model once the host gave up, with the cause", () => {
    const shown = presentProviderWait(
      {
        ...base,
        state: "exhausted",
        failure: {
          class: "transport_error",
          message: "No answer from the provider for 15 minutes after a connection retry: stream disconnected",
          code: null,
          retryable: false,
        },
        nextRetryAt: undefined,
        givesUpAt: undefined,
      } as unknown as ProviderWait,
      time,
    );
    expect(shown).toEqual({
      tone: "error",
      title: "Lost the connection to the model",
      detail: "No answer from the provider for 15 minutes after a connection retry: stream disconnected",
      offerRecovery: true,
    });
  });

  it("shows nothing without a wait or for a state this build does not know", () => {
    expect(presentProviderWait(undefined, time)).toBeNull();
    expect(presentProviderWait({ ...base, state: "paused" }, time)).toBeNull();
  });
});

