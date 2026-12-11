// The web adaptation's tests (moved from the deleted apps/web/src/v1/packages/client-runtime copy, devlog
// 2026-12-08-v1-packages-mirror-cleanup-phase3); GOAT 1's own cases stay in the sibling .test.ts file.
import { describe, expect, it, vi } from "vite-plus/test";

import { createPhoneInteraction } from "./phoneInteraction.ts";

describe("createPhoneInteraction", () => {
  it("emits cancel on active touch without emitting end and clears active state", () => {
    const touch = vi.fn();
    const orbit = vi.fn();
    const zoomBy = vi.fn();
    const onInteractionActive = vi.fn();
    const interaction = createPhoneInteraction({
      screenPoint: (point) => point,
      touch,
      orbit,
      zoomBy,
      onInteractionActive,
    });

    expect(interaction.begin(7, { x: 0.25, y: 0.5 })).toBe(true);
    interaction.move(7, { x: 0.4, y: 0.6 });
    // Mismatched pointerId must not cancel the active pointer.
    interaction.cancel(99);
    expect(touch).toHaveBeenCalledTimes(2);

    interaction.cancel(7);
    expect(touch).toHaveBeenNthCalledWith(1, "begin", { x: 0.25, y: 0.5 });
    expect(touch).toHaveBeenNthCalledWith(2, "move", { x: 0.4, y: 0.6 });
    expect(touch).toHaveBeenNthCalledWith(3, "cancel", { x: 0.4, y: 0.6 });
    expect(onInteractionActive).toHaveBeenLastCalledWith(false, "touch");

    // Subsequent end/cancel is a no-op once cleared.
    interaction.end(7);
    interaction.cancel();
    expect(touch).toHaveBeenCalledTimes(3);
  });

  it("cancels an active interaction without pointerId and handles orbit cancellation cleanly", () => {
    const touch = vi.fn();
    const onInteractionActive = vi.fn();
    const interaction = createPhoneInteraction({
      screenPoint: () => null,
      touch,
      orbit: vi.fn(),
      zoomBy: vi.fn(),
      onInteractionActive,
    });

    expect(interaction.begin(3, { x: 0.1, y: 0.1 })).toBe(true);
    interaction.cancel();
    expect(touch).not.toHaveBeenCalled();
    expect(onInteractionActive).toHaveBeenNthCalledWith(1, true, "orbit");
    expect(onInteractionActive).toHaveBeenNthCalledWith(2, false, "orbit");
  });
});
