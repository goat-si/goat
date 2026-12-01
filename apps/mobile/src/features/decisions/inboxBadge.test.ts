import * as Cause from "effect/Cause";
import { describe, expect, it } from "vite-plus/test";
import {
  Goat2CommandError,
  Goat2ResultUnknownError,
} from "../../../../../packages/v1/client-runtime/src/goat2/wire.ts";
import {
  decisionResponseErrorMessage,
  formatDecisionCommandFailure,
  inboxQueueWaitingCount,
  liveInboxBadgeCount,
} from "./inboxBadge.ts";

const DEFAULT_FALLBACK = "Could not send answer.";
const CONNECTION_LOST =
  "Connection lost while sending answer. Check the thread before trying again.";

describe("liveInboxBadgeCount", () => {
  it("returns summaryCount when demoEnabled is false and clamps negatives to 0", () => {
    expect(liveInboxBadgeCount({ demoEnabled: false, demoCount: 7, summaryCount: 3 })).toBe(3);
    expect(liveInboxBadgeCount({ demoEnabled: false, demoCount: 7, summaryCount: 0 })).toBe(0);
    expect(liveInboxBadgeCount({ demoEnabled: false, demoCount: 7, summaryCount: -4 })).toBe(0);
  });

  it("returns demoCount when demoEnabled is true and clamps negatives to 0", () => {
    expect(liveInboxBadgeCount({ demoEnabled: true, demoCount: 5, summaryCount: 2 })).toBe(5);
    expect(liveInboxBadgeCount({ demoEnabled: true, demoCount: 0, summaryCount: 2 })).toBe(0);
    expect(liveInboxBadgeCount({ demoEnabled: true, demoCount: -2, summaryCount: 2 })).toBe(0);
  });
});

describe("inboxQueueWaitingCount", () => {
  it("counts only items routed to person and excludes items routed to parent", () => {
    expect(inboxQueueWaitingCount({ items: [] })).toBe(0);
    expect(
      inboxQueueWaitingCount({
        items: [
          { routing: { routedTo: "parent" } },
          { routing: { routedTo: "parent" } },
        ],
      }),
    ).toBe(0);
    expect(
      inboxQueueWaitingCount({
        items: [
          { routing: { routedTo: "person" } },
          { routing: { routedTo: "parent" } },
          { routing: { routedTo: "person" } },
        ],
      }),
    ).toBe(2);
  });

  it("adds unlistedApprovals clamped to >= 0", () => {
    expect(
      inboxQueueWaitingCount({
        items: [
          { routing: { routedTo: "person" } },
          { routing: { routedTo: "parent" } },
        ],
        unlistedApprovals: 3,
      }),
    ).toBe(4);
    expect(
      inboxQueueWaitingCount({
        items: [{ routing: { routedTo: "person" } }],
        unlistedApprovals: 0,
      }),
    ).toBe(1);
    expect(
      inboxQueueWaitingCount({
        items: [{ routing: { routedTo: "person" } }],
        unlistedApprovals: -5,
      }),
    ).toBe(1);
  });
});

describe("decisionResponseErrorMessage", () => {
  it("maps Goat2ResultUnknownError objects and causes to the connection-lost message", () => {
    expect(
      decisionResponseErrorMessage({
        _tag: "Goat2ResultUnknownError",
        code: 1006,
        reason: "offline",
      }),
    ).toBe(CONNECTION_LOST);

    expect(
      decisionResponseErrorMessage(
        Cause.fail({
          _tag: "Goat2ResultUnknownError",
          code: 1006,
          reason: "offline",
        }),
      ),
    ).toBe(CONNECTION_LOST);

    expect(
      decisionResponseErrorMessage(
        Cause.fail(new Goat2ResultUnknownError({ code: 1006, reason: "offline" })),
      ),
    ).toBe(CONNECTION_LOST);
  });

  it("extracts trimmed Error messages, tagged error messages, and plain non-empty strings", () => {
    expect(decisionResponseErrorMessage(new Error("  Request timed out  "))).toBe(
      "Request timed out",
    );
    expect(
      decisionResponseErrorMessage({
        _tag: "Goat2CommandError",
        message: "  Request already resolved  ",
      }),
    ).toBe("Request already resolved");
    expect(
      decisionResponseErrorMessage(
        new Goat2CommandError({
          code: "conflict",
          reason: "already_resolved",
          message: "Request already resolved",
        }),
      ),
    ).toBe("Request already resolved");
    expect(decisionResponseErrorMessage("  Network unreachable  ")).toBe("Network unreachable");
  });

  it("falls back to default or custom fallback on blank strings, empty objects, null, or undefined", () => {
    expect(decisionResponseErrorMessage("")).toBe(DEFAULT_FALLBACK);
    expect(decisionResponseErrorMessage("   \n\t  ")).toBe(DEFAULT_FALLBACK);
    expect(decisionResponseErrorMessage({})).toBe(DEFAULT_FALLBACK);
    expect(decisionResponseErrorMessage({ message: "   " })).toBe(DEFAULT_FALLBACK);
    expect(decisionResponseErrorMessage({ message: 42 })).toBe(DEFAULT_FALLBACK);
    expect(decisionResponseErrorMessage(new Error("   "))).toBe(DEFAULT_FALLBACK);
    expect(decisionResponseErrorMessage(null)).toBe(DEFAULT_FALLBACK);
    expect(decisionResponseErrorMessage(undefined)).toBe(DEFAULT_FALLBACK);

    expect(decisionResponseErrorMessage("   ", "Custom fallback.")).toBe("Custom fallback.");
    expect(decisionResponseErrorMessage({}, "Custom fallback.")).toBe("Custom fallback.");
    expect(decisionResponseErrorMessage(null, "Custom fallback.")).toBe("Custom fallback.");
    expect(decisionResponseErrorMessage(undefined, "Custom fallback.")).toBe("Custom fallback.");
  });
});

describe("formatDecisionCommandFailure", () => {
  it("extracts a clean message from Cause.fail(new Error(...)) without a stack trace", () => {
    const error = new Error("Offline");
    const formatted = formatDecisionCommandFailure({ cause: Cause.fail(error) });
    expect(formatted).toBe("Offline");
    expect(formatted).not.toContain("\n");
    expect(formatted).not.toContain("at ");
  });

  it("maps Cause.fail(new Goat2ResultUnknownError(...)) to the connection-lost copy", () => {
    expect(
      formatDecisionCommandFailure({
        cause: Cause.fail(new Goat2ResultUnknownError({ code: 1006, reason: "offline" })),
      }),
    ).toBe(CONNECTION_LOST);
  });

  it("extracts the message from Cause.fail(new Goat2CommandError(...))", () => {
    expect(
      formatDecisionCommandFailure({
        cause: Cause.fail(
          new Goat2CommandError({
            code: "not_found",
            reason: "gone",
            message: "Already answered",
          }),
        ),
      }),
    ).toBe("Already answered");
  });

  it("falls back gracefully on empty and unknown causes", () => {
    expect(formatDecisionCommandFailure({ cause: Cause.empty })).toBe("Empty cause");
    expect(formatDecisionCommandFailure({ cause: Cause.fail(undefined) })).toBe(
      "Error: Unknown error: undefined",
    );
    expect(formatDecisionCommandFailure({ cause: Cause.fail(null) })).toBe(
      "Error: Unknown error: null",
    );
    expect(formatDecisionCommandFailure({ cause: Cause.fail({}) })).toBe("Error: {}");
    expect(formatDecisionCommandFailure({ cause: Cause.fail("") })).toBe("Error: Unknown error:");
  });
});
