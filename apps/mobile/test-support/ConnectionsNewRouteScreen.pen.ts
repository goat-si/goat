import { act } from "react";
import { EnvironmentId } from "@goat2/contracts";
import { buildMeshJoinQrUri, buildTempWebQrUri } from "@goat2/shared/qrApproval";
import * as removal from "../src/features/connection/confirmHubRemoval";
import { penPaths } from "../src/connection/penPaths";
import { expect, it, onTestFinished, vi } from "vite-plus/test";
import type { PairingView } from "../src/connection/penPairing";
import type { PenPairingScreenFixture } from "../src/features/connection/ConnectionsNewRouteScreen.test";

export function registerPenPairingScreenTests(fixture: PenPairingScreenFixture) {
  const { harness, MockPenPairingBusyError } = fixture;
  const setup = (...args: Parameters<typeof fixture.setup>) => {
    const screen = fixture.setup(...args);
    onTestFinished(() => screen[Symbol.dispose]());
    return screen;
  };
  it("shows the invalid-link error without dialing for an empty goat2://pair?pen= (#5673)", async () => {
    const screen = setup({ intent: "add-server" }, false);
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
  const machine = { nodeId: "machine-fixture", label: "Studio", environmentId: "new-hub", relays: [] };

  function scanningScreen(params: Parameters<typeof setup>[0]) {
    const screen = setup(params);
    harness.cameraPermission = { granted: true, status: "granted", canAskAgain: true };
    screen.rerender(params);
    expect(harness.onBarcodeScanned).toBeTypeOf("function");
    return screen;
  }

  function scan(data = PASTED_PEN_LINK) {
    return act(async () => { harness.onBarcodeScanned?.({ data }); });
  }

  function pairedPen(outcome?: "completed" | "pending" | "refused", environmentId = "new-hub") {
    harness.createMobilePenPairing.mockResolvedValue({
      pair: async () => ({ tag: "paired", machineNodeId: machine.nodeId, deviceId: "phone-1" }),
      identified: async () => {
        harness.penMachinesList.mockResolvedValue([
          { ...machine, nodeId: "unrelated", environmentId: "other-hub" },
          { ...machine, environmentId },
        ]);
        return outcome;
      },
    });
  }

  it.each(["completed", undefined] as const)("saves the identified Pen hub before removal (%s) and stays on Done", async (outcome) => {
    const screen = scanningScreen({ intent: "change-hub" });
    pairedPen(outcome);
    const saved = Promise.withResolvers<void>();
    harness.remember.mockReturnValueOnce(saved.promise);
    await scan();
    expect(harness.remember).toHaveBeenCalledWith({ intent: "change-hub", pairedEnvironmentId: "new-hub" });
    expect(harness.remove).not.toHaveBeenCalled();
    await act(async () => saved.resolve());
    expect(harness.remove.mock.calls).toEqual([["old-hub"]]);
    expect(harness.leave).not.toHaveBeenCalled();
    expect(screen.container.textContent).toContain("Machine paired");
    await screen.press("Done");
    expect(harness.leave).toHaveBeenCalledOnce();
  });

  it("keeps the old Pen hub if removal is declined", async () => {
    scanningScreen({ intent: "change-hub" });
    pairedPen("completed");
    const confirm = vi.spyOn(removal, "confirmHubRemoval").mockResolvedValueOnce(false);
    onTestFinished(() => confirm.mockRestore());
    await scan();
    expect(confirm).toHaveBeenCalledWith("old-hub", "Old hub");
    expect(harness.remove).not.toHaveBeenCalled();
  });

  it("keeps the Pen success card and reports failed hub removal", async () => {
    const screen = scanningScreen({ intent: "change-hub" });
    pairedPen("completed");
    harness.remove.mockRejectedValueOnce(new Error("offline"));
    await scan();
    expect(screen.container.textContent).toContain("couldn't remove Old hub");
    expect(screen.container.textContent).toContain("Machine paired");
  });

  it("does not remove the old hub when the Pen route changes during save", async () => {
    const screen = scanningScreen({ intent: "change-hub" });
    pairedPen("completed");
    const saved = Promise.withResolvers<void>();
    harness.remember.mockReturnValueOnce(saved.promise);
    await scan();
    expect(harness.remember).toHaveBeenCalledOnce();
    screen.rerender({ intent: "add-server" });
    await act(async () => saved.resolve());
    expect(harness.remove).not.toHaveBeenCalled();
  });

  it.each(["pending", "refused"] as const)("keeps the hub when Pen identity is %s", async (outcome) => {
    scanningScreen({ intent: "change-hub" });
    pairedPen(outcome);
    await scan();
    expect(harness.remember).not.toHaveBeenCalled();
    expect(harness.remove).not.toHaveBeenCalled();
  });

  it.each([["add-server", "new-hub"], ["change-hub", "old-hub"]] as const)(
    "does not remove the old hub for %s pairing with %s", async (intent, id) => {
      const screen = scanningScreen({ intent });
      pairedPen("completed", id);
      await scan();
      expect(screen.container.textContent).toContain("Machine paired");
      expect(harness.remove).not.toHaveBeenCalled();
    },
  );

  it.each([true, false])("rejects an unverified Add route invite before pairing (known machine %s)", async (known) => {
    const screen = scanningScreen({ routeFor: EnvironmentId.make("new-hub") });
    expect(screen.container.textContent).toContain("Settings › Machines › Devices that can connect › Pair a device");
    harness.penMachinesList.mockResolvedValue(known ? [{ ...machine, nodeId: "expected" }] : []);
    pairedPen("completed");
    await scan();
    expect(harness.createMobilePenPairing).not.toHaveBeenCalled();
    expect(harness.haptic).toHaveBeenCalledWith("error");
    expect(screen.container.textContent).toContain(known ? "different machine" : "cannot verify");
    await screen.press("Scan again");
    harness.penMachinesList.mockResolvedValue([machine]);
    await scan();
    expect(harness.createMobilePenPairing).toHaveBeenCalledOnce();
    expect(harness.remove).not.toHaveBeenCalled();
  });

  it.each(["mesh", "web"])("parks the scanner after closing %s approval until an explicit rescan", async (kind) => {
    const screen = scanningScreen({ intent: "hub" });
    const hash = "dtREBKVoRJMK2oTcdzpaEaj5dr7ZDGCulF_NNP1PzsI";
    const data = kind === "mesh" ? buildMeshJoinQrUri({
      joinChallenge: "abcdefghijklmnopqrstuv", newDevicePubKeyHash: hash,
      targetMeshId: "mesh_1", approverNodeId: "node_approver_1",
      requestId: "req_1234567890ab", nowMs: Date.now(), ttlSec: 90,
    }) : buildTempWebQrUri({
      qrSessionId: "sess_1234567890", nonce: "abcdefghijklmnopqrstuv", webPubKeyHash: hash,
      origin: "https://app.trygoat.ai", nowMs: Date.now(), ttlSec: 60,
    });
    await scan(data);
    await screen.press("Close approval");
    expect(screen.container.querySelector('button[aria-label="Cancel scan"]')).toBeNull();
    await scan(data);
    expect(screen.container.textContent).not.toContain("QR approval");
    await screen.press("Scan QR code");
    await scan(data);
    expect(screen.container.textContent).toContain("QR approval");
  });

  it("points the scanner to the desktop pairing action", () => {
    expect(setup({ intent: "hub" }).container.textContent).toContain(
      "Settings › Machines › Devices that can connect › Pair a device",
    );
  });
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
      const screen = setup({ intent: "hub" }, false);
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
    const screen = setup({ intent: "hub" }, false);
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
    const screen = setup({ intent: "hub" }, false);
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
    const screen = setup({ intent: "hub" }, false);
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

  it("routes a scanned Pen QR through createMobilePenPairing, shows PairingView states, awaits identified(), and refreshes paired machines", async () => {
    const screen = setup();
    harness.cameraPermission = { granted: true, status: "granted", canAskAgain: true };

    let emitView: ((view: { tag: string; [key: string]: unknown }) => void) | undefined;
    const pairDeferred = Promise.withResolvers<{ tag: "paired"; deviceId: string | null; machineNodeId: string }>();
    const identifiedDeferred = Promise.withResolvers<"completed">();
    const pairFn = vi.fn(() => pairDeferred.promise);
    const identifiedFn = vi.fn(() => identifiedDeferred.promise);

    harness.createMobilePenPairing.mockImplementationOnce(
      async (show: (view: { tag: string; [key: string]: unknown }) => void) => {
        emitView = show;
        return { pair: pairFn, identified: identifiedFn };
      },
    );

    screen.rerender({ intent: "hub" });
    expect(harness.onBarcodeScanned).not.toBeNull();

    const penQr = "goat2://pair?pen=AbCdEfGhIjKlMnOpQrStUvWxYz0123456789_-";
    await act(async () => {
      harness.onBarcodeScanned?.({ data: penQr });
      await Promise.resolve();
    });

    expect(harness.createMobilePenPairing).toHaveBeenCalledOnce();
    expect(pairFn).toHaveBeenCalledWith(penQr);
    expect(harness.connect).not.toHaveBeenCalled();

    act(() => emitView?.({ tag: "dialling", replacing: false }));
    expect(screen.container.textContent).toContain("Connecting to machine…");

    act(() => emitView?.({ tag: "requesting" }));
    expect(screen.container.textContent).toContain("Sending pairing request…");

    act(() => emitView?.({ tag: "code", code: "482917" }));
    expect(screen.container.textContent).toContain("482 917");

    screen.edit("Enter 6-digit code to verify", "482917");
    expect(screen.container.textContent).toContain("Codes match. Approve on GOAT Desktop.");

    harness.penMachinesList.mockResolvedValueOnce([
      {
        nodeId: "node-paired-11111111111111",
        noisePub: "pub1",
        relays: ["wss://relay.example"],
        phoneKeyRef: "goat.pen.key.1",
        pairedAt: 1_700_000_000_000,
      },
    ]);
    await act(async () => {
      emitView?.({ tag: "paired", deviceId: null });
      pairDeferred.resolve({ tag: "paired", deviceId: null, machineNodeId: "node-paired-11111111111111" });
      await pairDeferred.promise;
      await Promise.resolve();
    });

    expect(screen.container.textContent).toContain("Machine paired");
    expect(screen.container.textContent).toContain("Finishing machine setup…");

    const machine = {
      nodeId: "node-paired-11111111111111",
      noisePub: "pub1",
      relays: ["wss://relay.example"],
      phoneKeyRef: "goat.pen.key.1",
      pairedAt: 1_700_000_000_000,
      environmentId: "env-1",
      label: "Studio Mac",
    };
    // The stored list keeps the machine for every later read (the hub change reads it again).
    harness.penMachinesList.mockResolvedValue([machine]);
    await act(async () => {
      identifiedDeferred.resolve("completed");
      await identifiedDeferred.promise;
      await Promise.resolve();
    });

    expect(identifiedFn).toHaveBeenCalledOnce();
    expect(screen.container.textContent).toContain("Ready to connect");
    expect(screen.container.textContent).toContain("Studio Mac");

    try {
      await act(async () => penPaths.failed(machine.nodeId, "unreachable"));
      expect(harness.revalidateMachineIdentity).not.toHaveBeenCalled();
      harness.revalidateMachineIdentity.mockResolvedValueOnce("refused");
      harness.penMachinesList.mockResolvedValueOnce([{ ...machine, refusedAt: 1_700_000_100_000 }]);
      await act(async () => {
        penPaths.opened(machine.nodeId, "live", "direct");
        penPaths.closed(machine.nodeId, "live", "not-admitted");
      });
      expect(harness.revalidateMachineIdentity).toHaveBeenCalledExactlyOnceWith(machine.nodeId, machine.phoneKeyRef);
      expect(screen.container.textContent).toContain("Removed on machine · scan QR to pair again");
      expect(screen.container.textContent).not.toContain("Ready to connect");
      expect(screen.container.textContent).not.toContain("Machine paired");
    } finally {
      penPaths.forget(machine.nodeId);
    }
  });

  it("displays a calm busy message when PenPairingBusyError is thrown", async () => {
    const screen = setup();
    harness.createMobilePenPairing.mockResolvedValueOnce({
      pair: vi.fn(async () => {
        throw new MockPenPairingBusyError();
      }),
      identified: vi.fn(async () => undefined),
    });

    await act(async () => {
      screen.edit("Address", "goat2://pair?pen=busyTestPayload_123");
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(screen.container.textContent).toContain("already in progress");
    expect(harness.connect).not.toHaveBeenCalled();
  });

  it("shows refused and not-paired reasons and lets the user scan again", async () => {
    const screen = setup();
    harness.cameraPermission = { granted: true, status: "granted", canAskAgain: true };

    harness.createMobilePenPairing.mockResolvedValueOnce({
      pair: vi.fn(async () => ({ tag: "refused" as const, reason: "declined" })),
      identified: vi.fn(async () => undefined),
    });

    screen.rerender({ intent: "hub" });
    await act(async () => {
      harness.onBarcodeScanned?.({ data: "goat2://pair?pen=declinedPayload_123" });
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(screen.container.textContent).toContain("Pairing was declined on the machine.");
    const scanAgain = Array.from(screen.container.querySelectorAll("button")).find((button) =>
      button.textContent?.includes("Scan again"),
    );
    expect(scanAgain).toBeDefined();
    act(() => scanAgain?.click());
    expect(screen.container.textContent).not.toContain("Pairing was declined on the machine.");

    harness.createMobilePenPairing.mockResolvedValueOnce({
      pair: vi.fn(async () => ({ tag: "not-paired" as const, reason: "could not reach the server for pairing" })),
      identified: vi.fn(async () => undefined),
    });

    await act(async () => {
      harness.onBarcodeScanned?.({ data: "goat2://pair?pen=unreachablePayload_123" });
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(screen.container.textContent).toContain(
      "Could not reach the machine for pairing. Check that your phone is online and GOAT Desktop is awake, then try again.",
    );
  });

  it("still triggers Pen pairing for legacy goat:// QR scans and pasted Pen links", async () => {
    const screen = setup();
    harness.cameraPermission = { granted: true, status: "granted", canAskAgain: true };

    const scanPairFn = vi.fn(async () => ({ tag: "not-paired" as const, reason: "timed out" }));
    const pastePairFn = vi.fn(async () => ({ tag: "not-paired" as const, reason: "timed out" }));
    harness.createMobilePenPairing
      .mockResolvedValueOnce({ pair: scanPairFn, identified: vi.fn(async () => undefined) })
      .mockResolvedValueOnce({ pair: pastePairFn, identified: vi.fn(async () => undefined) });

    screen.rerender({ intent: "hub" });
    const legacyScanQr = "goat://pair?pen=legacyScanPayload_123";
    await act(async () => {
      harness.onBarcodeScanned?.({ data: legacyScanQr });
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(scanPairFn).toHaveBeenCalledWith(legacyScanQr);
    expect(harness.connect).not.toHaveBeenCalled();

    const legacyPasteQr = "goat://pair?pen=legacyPastePayload_456";
    await act(async () => {
      screen.edit("Pen link", legacyPasteQr);
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(pastePairFn).toHaveBeenCalledWith(legacyPasteQr);
    expect(harness.connect).not.toHaveBeenCalled();
  });

  it("surfaces and resumes a stored replacement without listing the old key as paired", async () => {
    const screen = setup();
    const nodeId = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
    harness.penMachinesList.mockResolvedValue([{
      nodeId, label: "Test Mac", environmentId: "env-1", relays: ["wss://relay.example"],
      noisePub: "pub", phoneKeyRef: "goat.pen.key.old", pairedAt: 1,
    }]);
    const listPendingNodeIds = vi.fn().mockResolvedValue([nodeId]);
    const resume = vi.fn(async (_nodeId: string): Promise<PairingView> => {
      listPendingNodeIds.mockResolvedValue([]);
      return { tag: "paired", deviceId: "phone" };
    }).mockResolvedValueOnce({ tag: "not-confirmed" });
    harness.getMobilePenMachines.mockResolvedValue({ list: harness.penMachinesList, listPendingNodeIds });
    harness.createMobilePenPairing.mockResolvedValue({ resume, identified: async () => "completed" });

    await act(async () => screen.rerender({ intent: "add-server" }));
    expect(screen.container.textContent).toContain("An earlier pairing attempt is still pending");
    expect(screen.container.textContent).not.toContain("Paired ·");
    const button = screen.container.querySelector<HTMLButtonElement>('button[aria-label="Resume pairing"]');
    expect(button).not.toBeNull();
    await act(async () => button?.click());
    expect(resume).toHaveBeenCalledExactlyOnceWith(nodeId);
    expect(screen.container.textContent).toContain("An earlier pairing attempt is still pending");
    await act(async () =>
      screen.container.querySelector<HTMLButtonElement>('button[aria-label="Resume pairing"]')?.click(),
    );
    expect(resume.mock.calls).toEqual([[nodeId], [nodeId]]);
    expect(screen.container.textContent).toContain("Ready to connect");
    expect(screen.container.textContent).toContain("Paired ·");
  });

  it("can resume and discard the scanned machine after confirmation times out", async () => {
    const screen = setup();
    const nodeId = "eeeeeeeeeeeeeeeeeeeeeeeeee";
    harness.getMobilePenMachines.mockResolvedValue({
      list: harness.penMachinesList,
      listPendingNodeIds: async () => ["aaaaaaaaaaaaaaaaaaaaaaaaaa", nodeId],
    });
    const resume = vi.fn(async (): Promise<PairingView> => ({ tag: "not-confirmed" }));
    const discardPending = vi.fn(async () => undefined);
    harness.createMobilePenPairing
      .mockResolvedValueOnce({ pair: async () => ({ tag: "pending-unresolved", nodeId }) })
      .mockResolvedValue({ resume, discardPending });
    await act(async () => screen.rerender({ intent: "add-server" }));
    await act(async () => {
      screen.edit("Pen link", "goat2://pair?pen=fixtureInvite");
      await Promise.resolve();
    });
    await act(async () =>
      screen.container.querySelector<HTMLButtonElement>('button[aria-label="Resume pairing"]')?.click(),
    );
    await act(async () =>
      screen.container.querySelector<HTMLButtonElement>('button[aria-label="Resume pairing"]')?.click(),
    );
    expect(resume.mock.calls).toEqual([[nodeId], [nodeId]]);
    await act(async () =>
      screen.container.querySelector<HTMLButtonElement>('button[aria-label="Discard and scan again"]')?.click(),
    );
    expect(discardPending).toHaveBeenCalledExactlyOnceWith(nodeId);
  });

  it("discards a stored pending attempt without dialing", async () => {
    const screen = setup();
    const nodeId = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
    const listPendingNodeIds = vi.fn().mockResolvedValue([nodeId]);
    const discardPending = vi.fn(async () => { listPendingNodeIds.mockResolvedValue([]); });
    harness.getMobilePenMachines.mockResolvedValue({
      list: harness.penMachinesList,
      listPendingNodeIds,
      discardPending,
    });

    await act(async () => screen.rerender({ intent: "add-server" }));
    await act(async () =>
      screen.container.querySelector<HTMLButtonElement>('button[aria-label="Discard and scan again"]')?.click(),
    );
    expect(discardPending).toHaveBeenCalledExactlyOnceWith(nodeId);
    expect(harness.createMobilePenPairing).not.toHaveBeenCalled();
    expect(screen.container.textContent).not.toContain("An earlier pairing attempt is still pending");
  });

  it("renders paired machines from getMobilePenMachines and retries identity recovery", async () => {
    const screen = setup();
    harness.penMachinesList.mockResolvedValue([
      {
        nodeId: "node-pending-9999999999999",
        noisePub: "pub-pending",
        relays: ["wss://relay.example"],
        phoneKeyRef: "goat.pen.key.pending",
        pairedAt: 1_700_000_000_000,
      },
    ]);

    await act(async () => {
      screen.rerender({ intent: "add-server" });
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(screen.container.textContent).toContain("node-pending-9999999999999");
    expect(screen.container.textContent).toContain("Completing setup…");

    harness.penMachinesList.mockResolvedValue([
      {
        nodeId: "node-pending-9999999999999",
        noisePub: "pub-pending",
        relays: ["wss://relay.example"],
        phoneKeyRef: "goat.pen.key.pending",
        pairedAt: 1_700_000_000_000,
        environmentId: "env-recovered",
        label: "Recovered Mac",
      },
    ]);

    const retryButton = Array.from(screen.container.querySelectorAll("button")).find((button) =>
      button.textContent?.includes("Retry"),
    );
    expect(retryButton).toBeDefined();

    await act(async () => {
      retryButton?.click();
      await Promise.resolve();
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(harness.recoverMachineIdentities).toHaveBeenCalledOnce();
    expect(screen.container.textContent).toContain("Recovered Mac");
    expect(screen.container.textContent).toContain("Paired");
  });

  it("handles getMobilePenMachines failures calmly without crashing", async () => {
    const screen = setup();
    harness.getMobilePenMachines.mockRejectedValue(new Error("Pen native module unavailable"));

    await act(async () => {
      screen.rerender({ intent: "hub" });
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(screen.container.textContent).toContain("Pen native module unavailable");
  });

  it("does not request camera permission on mount and requests it only when tapping to scan", async () => {
    harness.cameraPermission = { granted: false, status: "undetermined", canAskAgain: true };
    harness.requestCameraPermission.mockClear();
    const screen = setup({ intent: "hub" });
    expect(harness.requestCameraPermission).not.toHaveBeenCalled();

    const scanButton = screen.container.querySelector<HTMLButtonElement>(
      'button[aria-label="Scan QR code"]',
    );
    expect(scanButton).not.toBeNull();
    await act(async () => {
      scanButton?.click();
      await Promise.resolve();
    });
    expect(harness.requestCameraPermission).toHaveBeenCalledOnce();
  });

  it("shows the invited machine before dialing and repeats it next to the SAS code", async () => {
    let emitView: ((view: { tag: string; [key: string]: unknown }) => void) | undefined;
    const pairDeferred = Promise.withResolvers<{ tag: "paired"; deviceId: string | null }>();
    const pairFn = vi.fn(() => pairDeferred.promise);
    const identifiedFn = vi.fn(async () => "completed" as const);

    const screen = setup({ intent: "add-server" }, false);
    harness.createMobilePenPairing.mockImplementationOnce(
      async (show: (view: { tag: string; [key: string]: unknown }) => void) => {
        emitView = show;
        return { pair: pairFn, identified: identifiedFn };
      },
    );

    const penToken = "AbCdEfGhIjKlMnOpQrStUvWxYz0123456789_-";
    await act(async () => {
      screen.rerender({ intent: "add-server", pen: penToken });
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(harness.createMobilePenPairing).not.toHaveBeenCalled();
    expect(screen.container.textContent).toContain("Unverified machine · 192.168.1.10:47021");
    await screen.press("Continue pairing");
    expect(harness.createMobilePenPairing).toHaveBeenCalledOnce();
    expect(pairFn).toHaveBeenCalledWith(`goat2://pair?pen=${penToken}`);
    expect(harness.connect).not.toHaveBeenCalled();

    // Re-rendering with the same params must not trigger a duplicate dial.
    await act(async () => {
      screen.rerender({ intent: "add-server", pen: penToken });
      await Promise.resolve();
    });
    expect(harness.createMobilePenPairing).toHaveBeenCalledOnce();

    // A duplicate OS delivery may carry a new delivery marker. It shows the confirmation card again,
    // but the active pairing disables it instead of cancelling the in-flight verification.
    await act(async () => {
      screen.rerender({ intent: "add-server", pen: penToken, linkDelivery: "1" });
      await Promise.resolve();
      await Promise.resolve();
    });
    await act(async () => {
      screen.rerender({ intent: "add-server", pen: penToken, linkDelivery: "2" });
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(screen.container.textContent).toContain("Unverified machine · 192.168.1.10:47021");
    expect(harness.createMobilePenPairing).toHaveBeenCalledOnce();

    act(() => emitView?.({ tag: "code", code: "619402" }));
    expect(screen.container.textContent).toContain("619 402");
    expect(screen.container.textContent).toContain("matches machine 192.168.1.10:47021");
  });

  it("dials a development link after confirmation and identifies a replacement link separately", async () => {
    const pairFn = vi.fn(() => Promise.withResolvers<{ tag: "paired"; deviceId: string | null }>().promise);
    const screen = setup({ intent: "add-server" }, false, "development");
    harness.createMobilePenPairing.mockImplementationOnce(async () => ({ pair: pairFn, identified: vi.fn(async () => "completed" as const) }));

    // The router hands over only the payload; the link it came on was the development scheme.
    const penToken = "AbCdEfGhIjKlMnOpQrStUvWxYz0123456789_-";
    await act(async () => {
      screen.rerender({ intent: "add-server", pen: penToken });
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(screen.container.textContent).not.toContain("Pairing failed");
    await screen.press("Cancel");
    expect(harness.createMobilePenPairing).not.toHaveBeenCalled();
    const replacement = penToken + "second";
    await act(async () => screen.rerender({ intent: "add-server", pen: replacement }));
    expect(screen.container.textContent).toContain("Unverified machine · 192.168.1.20:47021");
    await screen.press("Continue pairing");
    expect(harness.createMobilePenPairing).toHaveBeenCalledOnce();
    expect(pairFn).toHaveBeenCalledWith(`goat2-dev://pair?pen=${replacement}`);
  });

  it("shows a calm error without dialing when params.pen is malformed", async () => {
    const screen = setup({ intent: "add-server" }, false);
    await act(async () => {
      screen.rerender({ intent: "add-server", pen: "not a valid pen payload!!" });
      await Promise.resolve();
    });

    expect(harness.createMobilePenPairing).not.toHaveBeenCalled();
    expect(harness.connect).not.toHaveBeenCalled();
    expect(screen.container.textContent).toContain("Invalid pairing link");
  });

  it("handles the same malformed pen deep link again when a redelivery retargets the open form (#5790)", async () => {
    const screen = setup({ intent: "add-server" }, false);
    const params = { intent: "add-server" as const, pen: "not a valid pen payload!!" };
    await act(async () => {
      screen.rerender({ ...params, linkDelivery: "1" });
      await Promise.resolve();
    });
    expect(screen.container.textContent).toContain("Invalid pairing link");

    await screen.press("Cancel");
    expect(screen.container.textContent).not.toContain("Invalid pairing link");

    await act(async () => {
      screen.rerender({ ...params, linkDelivery: "2" });
      await Promise.resolve();
    });
    expect(screen.container.textContent).toContain("Invalid pairing link");
  });

  const TAILSCALE_LINE =
    "To pair over Tailscale, turn on Tailscale on both this phone and the machine, signed in to the same tailnet.";
  const ALERTS_LINE = "Without an account, this phone gets alerts only while GOAT is open on it.";

  it("says how to pair over Tailscale and that alerts need GOAT open without an account", () => {
    const screen = setup({ intent: "hub" });
    expect(screen.container.textContent).toContain(TAILSCALE_LINE);
    expect(screen.container.textContent).toContain(ALERTS_LINE);
  });

  const GOAT2_MANUAL_HINT =
    "This looks like a GOAT 2 computer. Address and code are for GOAT 1 hubs. To pair GOAT 2, open Settings › Machines › Devices that can connect › Pair a device on the computer, then scan its QR code or paste its pairing link below.";

  it("tells a GOAT 2 computer's six-digit code or Pen address apart from a hub pairing code and dials nothing", async () => {
    const screen = setup();
    harness.connect.mockClear();
    screen.edit("Address", "100.101.102.103");
    screen.edit("Code", "482 913");
    await screen.submit();
    expect(harness.connect).not.toHaveBeenCalled();
    expect(screen.container.textContent).toContain(GOAT2_MANUAL_HINT);

    screen.edit("Address", "100.101.102.103:47021");
    screen.edit("Code", "anything");
    await screen.submit();
    expect(harness.connect).not.toHaveBeenCalled();
    expect(screen.container.textContent).toContain(GOAT2_MANUAL_HINT);

    // A GOAT 1 hub's opaque pairing code still dials.
    screen.edit("Address", "100.101.102.103:3773");
    screen.edit("Code", "pairing-token");
    await screen.submit();
    expect(harness.connect).toHaveBeenCalledTimes(1);
  });

  it("keeps the paired card when Connect resubmits the pasted Pen link whose invite was just used (#4774)", async () => {
    const screen = setup();
    const pairFn = vi.fn(async () => ({ tag: "paired" as const, deviceId: "phone-1" }));
    const retryFn = vi.fn(async () => ({
      tag: "not-paired" as const,
      reason: "Can't reach the machine over Tailscale. Open Tailscale on this phone.",
    }));
    harness.createMobilePenPairing
      .mockResolvedValueOnce({ pair: pairFn, identified: vi.fn(async () => "completed" as const) })
      .mockResolvedValue({ pair: retryFn, identified: vi.fn(async () => undefined) });

    const link = "goat2://pair?pen=usedInvitePayload_4774";
    await act(async () => {
      screen.edit("Address", link);
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(pairFn).toHaveBeenCalledWith(link);
    expect(screen.container.textContent).toContain("Machine paired");

    await screen.submit();
    await act(async () => {
      await Promise.resolve();
    });

    expect(retryFn).not.toHaveBeenCalled();
    expect(screen.container.textContent).toContain("Machine paired");
    expect(screen.container.textContent).not.toContain("Tailscale. Open Tailscale");
    expect(screen.container.textContent).not.toContain("Not paired");
  });

  it("does not dial the same Pen link twice while its pairing runs, and still retries it after a failure (#4774)", async () => {
    const screen = setup();
    let emitView: ((view: { tag: string; [key: string]: unknown }) => void) | undefined;
    const running = Promise.withResolvers<{ tag: "not-paired"; reason: string }>();
    const firstPair = vi.fn(() => running.promise);
    const retryPair = vi.fn(async () => ({ tag: "paired" as const, deviceId: "phone-1" }));
    harness.createMobilePenPairing
      .mockImplementationOnce(async (show: (view: { tag: string; [key: string]: unknown }) => void) => {
        emitView = show;
        return { pair: firstPair, identified: vi.fn(async () => undefined) };
      })
      .mockResolvedValue({ pair: retryPair, identified: vi.fn(async () => "completed" as const) });

    const link = "goat2://pair?pen=runningInvitePayload_4774";
    await act(async () => {
      screen.edit("Pen link", link);
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(firstPair).toHaveBeenCalledOnce();
    act(() => emitView?.({ tag: "code", code: "482917" }));

    // The return key on the pasted link while its pairing runs: the code stays, nothing dials again.
    await screen.pressReturn("Pen link");
    expect(retryPair).not.toHaveBeenCalled();
    expect(screen.container.textContent).toContain("482 917");
    expect(screen.container.textContent).not.toContain("already in progress");

    await act(async () => {
      running.resolve({ tag: "not-paired", reason: "timed out" });
      await running.promise;
      await Promise.resolve();
    });
    expect(screen.container.textContent).toContain("timed out");

    // A failed attempt may be retried with the same link.
    await screen.pressReturn("Pen link");
    await act(async () => {
      await Promise.resolve();
    });
    expect(retryPair).toHaveBeenCalledWith(link);
    expect(screen.container.textContent).toContain("Machine paired");
  });

  it("renders PairingViewCard above PairingScanCard for goat2://pair?pen= deep links so the 6-digit code appears above the fold, and scrolls to top on pasted/invalid Pen links (#4812 P2)", async () => {
    let emitView: ((view: { tag: string; [key: string]: unknown }) => void) | undefined;
    const pairDeferred = Promise.withResolvers<{ tag: "paired"; deviceId: string | null }>();

    const screen = setup({ intent: "add-server" }, false);
    harness.createMobilePenPairing.mockImplementationOnce(
      async (show: (view: { tag: string; [key: string]: unknown }) => void) => {
        emitView = show;
        return { pair: vi.fn(() => pairDeferred.promise), identified: vi.fn(async () => "completed" as const) };
      },
    );

    const penToken = "AbCdEfGhIjKlMnOpQrStUvWxYz0123456789_-";
    await act(async () => {
      screen.rerender({ intent: "add-server", pen: penToken });
      await Promise.resolve();
      await Promise.resolve();
    });
    await screen.press("Continue pairing");
    act(() => emitView?.({ tag: "code", code: "619402" }));

    const text = screen.container.textContent ?? "";
    expect(text.indexOf("619 402")).toBeGreaterThanOrEqual(0);
    expect(text.indexOf("Scan QR code")).toBeGreaterThanOrEqual(0);
    expect(text.indexOf("619 402")).toBeLessThan(text.indexOf("Scan QR code"));

    // Submitting an invalid Pen link from Advanced dismisses the keyboard, scrolls to top, and shows the error above Scan QR code.
    harness.dismissKeyboard.mockClear();
    harness.scrollTo.mockClear();
    await act(async () => {
      screen.edit("Pen link", "not-a-pen-link");
    });
    await screen.pressReturn("Pen link");
    expect(harness.dismissKeyboard).toHaveBeenCalled();
    expect(harness.scrollTo).toHaveBeenCalledWith({ y: 0, animated: true });
    const errorText = screen.container.textContent ?? "";
    expect(errorText.indexOf("Pairing failed")).toBeGreaterThanOrEqual(0);
    expect(errorText.indexOf("Pairing failed")).toBeLessThan(errorText.indexOf("Scan QR code"));
  });

  it("renders simulator no-camera recovery with 1-tap Paste pairing link and never mounts CameraView", async () => {
    const screen = setup({ intent: "hub" }, false);
    const pairFn = vi.fn(async () => ({ tag: "paired" as const, deviceId: "phone-1" }));
    harness.createMobilePenPairing.mockResolvedValue({
      pair: pairFn,
      identified: vi.fn(async () => "completed" as const),
      cancelActivePairing: vi.fn(async () => undefined),
      discardPending: vi.fn(async () => undefined),
    });
    harness.isDevice = false;
    harness.cameraPermission = { granted: true, status: "granted", canAskAgain: true };
    harness.clipboardText = '  “goat2://pair?pen=AbCdEfGhIjKlMnOpQrStUvWxYz0123456789_-”  ';
    screen.rerender({ intent: "hub" });

    expect(harness.onBarcodeScanned).toBeNull();
    expect(screen.container.textContent).toContain("Camera unavailable on this device");

    const pasteButton = Array.from(screen.container.querySelectorAll("button")).find((el) =>
      el.textContent?.includes("Paste pairing link"),
    );
    expect(pasteButton).toBeDefined();
    await act(async () => {
      pasteButton?.click();
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(pairFn).toHaveBeenCalledWith("goat2://pair?pen=AbCdEfGhIjKlMnOpQrStUvWxYz0123456789_-");
  });

  it("rejects wrong-channel goat2-dev:// links on a production build and non-GOAT QRs before dialing", async () => {
    const screen = setup({ intent: "hub" }, false);
    harness.cameraPermission = { granted: true, status: "granted", canAskAgain: true };
    harness.appVariant = "production";
    screen.rerender({ intent: "hub" });

    await act(async () => {
      harness.onBarcodeScanned?.({ data: "goat2-dev://pair?pen=AbCdEfGhIjKlMnOpQrStUvWxYz0123456789_-" });
      await Promise.resolve();
    });
    expect(harness.createMobilePenPairing).not.toHaveBeenCalled();
    expect(harness.connect).not.toHaveBeenCalled();
    expect(screen.container.textContent).toContain("GOAT 2 Dev");

    // Non-GOAT Wi-Fi QR is rejected without calling hub connect.
    harness.clipboardText = "WIFI:S:HomeNet;T:WPA;P:secret;;";
    const pasteButton = Array.from(screen.container.querySelectorAll("button")).find((el) =>
      el.textContent?.includes("Paste pairing link"),
    );
    await act(async () => {
      pasteButton?.click();
      await Promise.resolve();
    });
    expect(harness.connect).not.toHaveBeenCalled();
    expect(screen.container.textContent).toContain("Not a GOAT pairing code");

    // Bare 6-digit SAS code pasted into clipboard explains the verification flow without dialing.
    harness.clipboardText = "482 917";
    await act(async () => {
      pasteButton?.click();
      await Promise.resolve();
    });
    expect(harness.connect).not.toHaveBeenCalled();
    expect(screen.container.textContent).toContain("6-digit verification code");
  });

  it("shows inline denied camera recovery with Open Settings and refreshes permission on AppState active", async () => {
    const screen = setup({ intent: "hub" }, false);
    harness.cameraPermission = { granted: false, status: "denied", canAskAgain: false };
    screen.rerender({ intent: "hub" });

    expect(screen.container.textContent).toContain("Camera access is turned off");
    const openSettingsBtn = Array.from(screen.container.querySelectorAll("button")).find((el) =>
      el.textContent?.includes("Open Settings"),
    );
    expect(openSettingsBtn).toBeDefined();
    act(() => openSettingsBtn?.click());
    expect(harness.openSettings).toHaveBeenCalledOnce();

    harness.getCameraPermission.mockClear();
    await act(async () => {
      for (const listener of harness.appStateListeners) listener("active");
      await Promise.resolve();
    });
    expect(harness.getCameraPermission).toHaveBeenCalledOnce();
  });

  it("prompts on beforeRemove during active Pen pairing and calls cancelActivePairing({ discardPending: true }) on confirm and unmount", async () => {
    const screen = setup({ intent: "hub" }, false);
    const cancelActivePairing = vi.fn(async () => undefined);
    const pairDeferred = Promise.withResolvers<{ tag: "superseded" }>();
    let emitView: ((view: { tag: string; [key: string]: unknown }) => void) | undefined;
    harness.createMobilePenPairing.mockImplementationOnce(
      async (show: (view: { tag: string; [key: string]: unknown }) => void) => {
        emitView = show;
        return {
          pair: vi.fn(() => pairDeferred.promise),
          identified: vi.fn(async () => undefined),
          cancelActivePairing,
          discardPending: vi.fn(async () => undefined),
        };
      },
    );
    await act(async () => {
      screen.edit("Pen link", "goat2://pair?pen=AbCdEfGhIjKlMnOpQrStUvWxYz0123456789_-");
      await Promise.resolve();
      await Promise.resolve();
    });
    act(() => emitView?.({ tag: "code", code: "482917" }));

    const preventDefault = vi.fn();
    await act(async () => {
      for (const listener of harness.beforeRemoveListeners) {
        listener({ preventDefault, data: { action: { type: "GO_BACK" } } });
      }
    });
    expect(preventDefault).toHaveBeenCalledOnce();
    expect(harness.alert).toHaveBeenCalledWith(
      "Cancel pairing?",
      expect.stringContaining("verification code"),
      expect.any(Array),
    );

    // Confirming "Cancel pairing" calls cancelActivePairing({ discardPending: true }).
    const buttons = harness.alert.mock.calls.at(-1)?.[2] as Array<{ text: string; onPress?: () => void }>;
    const confirmCancel = buttons.find((btn) => btn.text === "Cancel pairing");
    await act(async () => {
      confirmCancel?.onPress?.();
      await Promise.resolve();
    });
    expect(cancelActivePairing).toHaveBeenCalledWith({ discardPending: true });
  });

  it("lights the QR code with the torch while scanning, and turns it off when the scan stops", async () => {
    const screen = setup();
    harness.cameraPermission = { granted: true, status: "granted", canAskAgain: true };
    screen.rerender({ intent: "hub" });
    expect(harness.onBarcodeScanned).not.toBeNull();
    expect(harness.torch).toBe(false);
    const press = (label: string) =>
      act(() => screen.container.querySelector<HTMLButtonElement>(`button[aria-label="${label}"]`)?.click());
    press("Turn on flashlight");
    expect(harness.torch).toBe(true);
    press("Turn off flashlight");
    expect(harness.torch).toBe(false);
    press("Turn on flashlight");
    press("Cancel scan");
    expect(screen.container.querySelector('button[aria-label="Turn off flashlight"]')).toBeNull();
    await act(async () => {
      screen.container.querySelector<HTMLButtonElement>('button[aria-label="Scan QR code"]')?.click();
      await Promise.resolve();
    });
    expect(harness.torch).toBe(false);
  });
}
