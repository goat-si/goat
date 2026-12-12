import { act } from "react";
import { expect, it, vi } from "vite-plus/test";
import { harness, setup } from "../../../test-support/ConnectionsNewRouteScreen.harness";

it("shows the invalid-link error without dialing for an empty goat2://pair?pen= (#5673)", async () => {
  using screen = setup({ intent: "add-server" }, false);
  expect(screen.container.textContent).not.toContain("Invalid pairing link");

  // React Navigation hands over goat2://pair?pen= as { pen: "" }.
  await act(async () => {
    screen.rerender({ intent: "add-server", pen: "" });
    await Promise.resolve();
  });

  expect(harness.createMobilePenPairing).not.toHaveBeenCalled();
  expect(harness.connect).not.toHaveBeenCalled();
  expect(screen.container.textContent).toContain("Invalid pairing link. Scan the QR code again.");
});

const PASTED_PEN_LINK = "goat2://pair?pen=AbCdEfGhIjKlMnOpQrStUvWxYz0123456789_-";
const CLIPBOARD_UNREADABLE = "Could not read the clipboard. Paste the link manually under Advanced.";
const CLIPBOARD_NOT_PASTED =
  "GOAT could not read a link from the clipboard. If iOS asks, choose Allow Paste, or paste the link under Advanced.";

function pasteButtonIn(container: HTMLElement) {
  const button = Array.from(container.querySelectorAll("button")).find((el) =>
    el.textContent?.includes("Paste pairing link"),
  );
  if (!button) throw new Error("Missing Paste pairing link button");
  return button;
}

it("accepts a pasted link however long the person takes to answer the iOS paste prompt (#5652)", async () => {
  vi.useFakeTimers();
  try {
    using screen = setup({ intent: "hub" }, false);
    const pairFn = vi.fn(async () => ({ tag: "paired" as const, deviceId: "phone-1" }));
    harness.createMobilePenPairing.mockResolvedValue({
      pair: pairFn,
      identified: vi.fn(async () => "completed" as const),
    });
    // iOS holds UIPasteboard reads until the person answers "Allow Paste".
    const prompt = Promise.withResolvers<string>();
    harness.clipboardRead = () => prompt.promise;
    harness.clipboardHasText = true;

    await act(async () => {
      pasteButtonIn(screen.container).click();
      await vi.advanceTimersByTimeAsync(9_000);
    });
    expect(screen.container.textContent).not.toContain(CLIPBOARD_UNREADABLE);

    await act(async () => {
      prompt.resolve(PASTED_PEN_LINK);
      await vi.advanceTimersByTimeAsync(0);
    });
    expect(pairFn).toHaveBeenCalledWith(PASTED_PEN_LINK);
    expect(screen.container.textContent).not.toContain("Pairing failed");
  } finally {
    vi.useRealTimers();
  }
});

it("says no link was pasted, not that the clipboard is empty, when iOS returns no text for a clipboard that has some (#5652)", async () => {
  using screen = setup({ intent: "hub" }, false);
  // "Don't Allow Paste" (or a clipboard without plain text) reads as "" although hasStrings is true.
  harness.clipboardText = "";
  harness.clipboardHasText = true;
  await act(async () => {
    pasteButtonIn(screen.container).click();
    await Promise.resolve();
  });
  expect(harness.createMobilePenPairing).not.toHaveBeenCalled();
  expect(screen.container.textContent).toContain(CLIPBOARD_NOT_PASTED);
  expect(screen.container.textContent).not.toContain("Clipboard is empty");

  // A clipboard that really is empty still says so.
  harness.clipboardHasText = false;
  await act(async () => {
    pasteButtonIn(screen.container).click();
    await Promise.resolve();
  });
  expect(screen.container.textContent).toContain("Clipboard is empty");
});

it("clears a pasted pairing link from the clipboard once it paired, and only then (#5667)", async () => {
  using screen = setup({ intent: "hub" }, false);
  const pasted = '  “goat2://pair?pen=AbCdEfGhIjKlMnOpQrStUvWxYz0123456789_-”  ';
  harness.clipboardText = pasted;
  harness.createMobilePenPairing.mockResolvedValueOnce({
    pair: vi.fn(async () => ({ tag: "refused" as const, reason: "declined" })),
    identified: vi.fn(async () => undefined),
  });
  await act(async () => {
    pasteButtonIn(screen.container).click();
    await Promise.resolve();
    await Promise.resolve();
  });
  expect(screen.container.textContent).toContain("Pairing refused");
  expect(harness.clearConsumedPairingLink).not.toHaveBeenCalled();

  act(() => {
    Array.from(screen.container.querySelectorAll("button"))
      .find((el) => el.textContent === "Scan again")
      ?.click();
  });
  harness.createMobilePenPairing.mockResolvedValueOnce({
    pair: vi.fn(async () => ({ tag: "paired" as const, deviceId: "phone-1" })),
    identified: vi.fn(async () => "completed" as const),
  });
  await act(async () => {
    pasteButtonIn(screen.container).click();
    await Promise.resolve();
    await Promise.resolve();
  });
  expect(screen.container.textContent).toContain("Machine paired");
  // The text exactly as read, so the native side can tell it is still what the clipboard holds.
  expect(harness.clearConsumedPairingLink).toHaveBeenCalledExactlyOnceWith(pasted);
});

it("leaves the clipboard alone when a scanned QR pairs (#5667)", async () => {
  using screen = setup({ intent: "hub" }, false);
  harness.cameraPermission = { granted: true, status: "granted", canAskAgain: true };
  harness.clipboardText = "goat2://pair?pen=AbCdEfGhIjKlMnOpQrStUvWxYz0123456789_-";
  harness.createMobilePenPairing.mockResolvedValueOnce({
    pair: vi.fn(async () => ({ tag: "paired" as const, deviceId: "phone-1" })),
    identified: vi.fn(async () => "completed" as const),
  });
  screen.rerender({ intent: "hub" });
  await act(async () => {
    harness.onBarcodeScanned?.({ data: harness.clipboardText });
    await Promise.resolve();
    await Promise.resolve();
  });
  expect(screen.container.textContent).toContain("Machine paired");
  expect(harness.clearConsumedPairingLink).not.toHaveBeenCalled();
});
