import * as Effect from "effect/Effect";
import * as Stream from "effect/Stream";
import { describe, expect, it, vi } from "vite-plus/test";

vi.mock("@goat2/client-runtime/state/runtime", () => ({
  createEnvironmentCommand: (_runtime: unknown, spec: { readonly label: string }) => ({
    label: spec.label,
  }),
}));
vi.mock("../../connection/runtime", () => ({
  connectionAtomRuntime: { atom: vi.fn() },
}));
vi.mock("../../state/atom-registry", () => ({
  appAtomRegistry: { get: vi.fn(), subscribe: vi.fn() },
}));
vi.mock("../../state/use-atom-command", () => ({
  useAtomCommand: vi.fn(),
}));

import {
  createGoat2PreviewFramesStream,
  executeGoat2LiveViewInput,
  executeGoat2LiveViewTakeControl,
} from "./useGoat2LiveView";

describe("useGoat2LiveView capability preflight & stream error classification (P3-18)", () => {
  it("emits host_unsupported without subscribing when host lacks browser_preview_frames", async () => {
    const subscribeSpy = vi.fn(() => Stream.empty);
    const client = {
      "goat2.phoneCapabilities": () => Effect.succeed(["computer_use_stop"]),
      "goat2.subscribePreviewFrames": subscribeSpy,
    };

    const events = await Effect.runPromise(
      Stream.runCollect(
        createGoat2PreviewFramesStream(client, {
          threadId: "t-1",
          surface: "browser",
          tabId: "tab-1",
        }),
      ),
    );

    expect([...events]).toEqual([{ type: "unavailable", reason: "host_unsupported" }]);
    expect(subscribeSpy).not.toHaveBeenCalled();
  });

  it("classifies stream errors into permission_denied, remote_unsupported, and disconnected", async () => {
    const errorCases: ReadonlyArray<readonly [unknown, string]> = [
      [{ code: "not_authorized", message: "denied" }, "permission_denied"],
      [{ code: "remote_unsupported", message: "update host" }, "remote_unsupported"],
      [{ _tag: "Goat2WireClosedError", code: 1006, reason: "" }, "disconnected"],
    ];

    for (const [wireErr, expectedReason] of errorCases) {
      const client = {
        "goat2.phoneCapabilities": () => Effect.succeed(["browser_preview_frames"]),
        "goat2.subscribePreviewFrames": () => Stream.fail(wireErr),
      };
      const events = await Effect.runPromise(
        Stream.runCollect(
          createGoat2PreviewFramesStream(client, {
            threadId: "t-1",
            surface: "browser",
            tabId: "tab-1",
          }),
        ),
      );
      expect([...events]).toEqual([{ type: "unavailable", reason: expectedReason }]);
    }
  });

  it("refuses takeControl and sendInput locally without sending wire commands when host lacks live_view_control", async () => {
    const takeSpy = vi.fn(() => Effect.succeed(null));
    const inputSpy = vi.fn(() => Effect.succeed(null));
    const client = {
      "goat2.phoneCapabilities": () => Effect.succeed(["browser_preview_frames"]),
      "goat2.liveViewTakeControl": takeSpy,
      "goat2.liveViewInput": inputSpy,
    };

    const takeErr = await Effect.runPromise(
      Effect.flip(
        executeGoat2LiveViewTakeControl(client, {
          threadId: "t-1",
          surface: "browser",
          tabId: "tab-1",
        }),
      ),
    );
    const inputErr = await Effect.runPromise(
      Effect.flip(
        executeGoat2LiveViewInput(client, {
          threadId: "t-1",
          surface: "browser",
          tabId: "tab-1",
          event: { type: "reload" },
        }),
      ),
    );

    expect((takeErr as Error).message).toBe("Live control is not enabled on this host.");
    expect((inputErr as Error).message).toBe("Live control is not enabled on this host.");
    expect(takeSpy).not.toHaveBeenCalled();
    expect(inputSpy).not.toHaveBeenCalled();
  });
});
