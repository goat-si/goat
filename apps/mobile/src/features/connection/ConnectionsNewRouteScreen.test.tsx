import { act } from "react";
import { EnvironmentId } from "@goat2/contracts";
import * as Cause from "effect/Cause";
import { AsyncResult } from "effect/reactivity";
import { expect, it, vi } from "vite-plus/test";

import { MockPenPairingBusyError, failure, harness, setup, type Result } from "../../../test-support/ConnectionsNewRouteScreen.harness";
import { registerPenPairingScreenTests } from "../../../test-support/ConnectionsNewRouteScreen.pen";
import { setPendingConnectionError } from "../../state/use-remote-environment-registry";

export type PenPairingScreenFixture = {
  readonly setup: typeof setup;
  readonly harness: typeof harness;
  readonly MockPenPairingBusyError: typeof MockPenPairingBusyError;
};

it("shows only its own failure and preserves another feature's error on edit and leave", async () => {
  using screen = setup();
  expect(screen.container.textContent).not.toContain("Could not send the message.");
  screen.edit("Address", "https://pairing.invalid");
  await screen.submit();
  expect(screen.container.textContent).toContain("Pairing code expired.");
  expect(screen.container.textContent).toContain("Pairing code");
  screen.rerender();
  expect(screen.globalError).toBe("Could not send the message.");
  screen.edit("Code", "replacement-code");
  expect(screen.container.textContent).not.toContain("Pairing code expired.");
  screen.unmount();
  screen.rerender();
  expect(screen.globalError).toBe("Could not send the message.");
});

it.each(["failure", "success", "rejection", "unsupported"] as const)(
  "ignores an old %s after an edit and a newer submission",
  async (outcome) => {
    using screen = setup();
    const old = Promise.withResolvers<Result>();
    const current = Promise.withResolvers<Result>();
    harness.connect.mockReturnValueOnce(old.promise).mockReturnValueOnce(current.promise);
    screen.edit("Address", "https://first.invalid");
    await screen.submit();
    screen.edit("Address", "https://second.invalid");
    await screen.submit();
    expect(harness.connect).toHaveBeenCalledTimes(2);
    setPendingConnectionError("Git refresh failed.");
    screen.rerender();
    await act(async () => {
      if (outcome === "rejection") old.reject(new Error("Old rejection"));
      else
        old.resolve(
          outcome === "success"
            ? AsyncResult.success(EnvironmentId.make("stale-hub"))
            : outcome === "unsupported"
              ? AsyncResult.failure<EnvironmentId, Error>(
                  Cause.fail(
                    Object.assign(new Error("Old unsupported client"), { reason: "unsupported" }),
                  ),
                )
              : failure("Old failure"),
        );
      await old.promise.catch(() => {});
    });
    expect(screen.container.textContent).toContain("Connecting");
    expect(screen.container.textContent).not.toContain("Old failure");
    expect(screen.container.textContent).not.toContain("Old rejection");
    expect(harness.remember).not.toHaveBeenCalled();
    expect(harness.remove).not.toHaveBeenCalled();
    expect(harness.leave).not.toHaveBeenCalled();
    expect(harness.alert).not.toHaveBeenCalled();
    await act(async () => {
      current.resolve(failure("Current failure"));
      await current.promise;
    });
    expect(screen.container.textContent).toContain("Current failure");
    expect(screen.globalError).toBe("Git refresh failed.");
  },
);

it("ignores a result when a different dev pairing link replaces the route", async () => {
  using screen = setup({ pairingUrl: "https://first.invalid", autoConnect: "true" }, true);
  const pending = Promise.withResolvers<Result>();
  harness.connect.mockReturnValueOnce(pending.promise);
  screen.rerender({ pairingUrl: "https://second.invalid", autoConnect: "true" });
  expect(harness.connect).toHaveBeenLastCalledWith("https://second.invalid", undefined);
  screen.rerender({ pairingUrl: "https://third.invalid" });
  await act(async () => {
    pending.resolve(failure("Replaced link failed"));
    await pending.promise;
  });
  expect(screen.container.textContent).not.toContain("Replaced link failed");
  expect(
    screen.container.querySelector<HTMLInputElement>('input[aria-label="Address"]')?.value,
  ).toBe("https://third.invalid");
  expect(harness.leave).not.toHaveBeenCalled();
});

it("keeps the old hub when a link replaces an open change-hub route", async () => {
  using screen = setup({ intent: "change-hub" }, true);
  const pairing = Promise.withResolvers<Result>();
  harness.connect.mockReturnValueOnce(pairing.promise);
  screen.rerender({ intent: "add-server", pairingUrl: "https://new.invalid", autoConnect: "1" });
  expect(harness.connect).toHaveBeenCalledWith("https://new.invalid", undefined);
  const newHub = EnvironmentId.make("new-hub");
  await act(async () => {
    pairing.resolve(AsyncResult.success(newHub));
    await pairing.promise;
  });
  expect(harness.remember).toHaveBeenCalledWith({
    intent: "add-server",
    pairedEnvironmentId: newHub,
  });
  expect(harness.remove).not.toHaveBeenCalled();
  expect(harness.leave).toHaveBeenCalledOnce();
});

it("starts the replacement auto-connect for the same URL and ignores the previous completion", async () => {
  using screen = setup({ intent: "change-hub" }, true);
  const oldPairing = Promise.withResolvers<Result>();
  const newPairing = Promise.withResolvers<Result>();
  harness.connect.mockReturnValueOnce(oldPairing.promise).mockReturnValueOnce(newPairing.promise);
  const pairingUrl = "https://same.invalid";
  screen.rerender({ intent: "change-hub", pairingUrl, autoConnect: "1" });
  screen.rerender({ intent: "add-server", pairingUrl, autoConnect: "1" });
  expect(harness.connect).toHaveBeenCalledTimes(2);
  screen.rerender({ intent: "add-server", pairingUrl, autoConnect: "1" });
  expect(harness.connect).toHaveBeenCalledTimes(2);
  await act(async () => {
    oldPairing.resolve(AsyncResult.success(EnvironmentId.make("stale-hub")));
    await oldPairing.promise;
  });
  expect(harness.remember).not.toHaveBeenCalled();
  expect(harness.remove).not.toHaveBeenCalled();
  expect(harness.leave).not.toHaveBeenCalled();
  const newHub = EnvironmentId.make("new-hub");
  await act(async () => {
    newPairing.resolve(AsyncResult.success(newHub));
    await newPairing.promise;
  });
  expect(harness.remember).toHaveBeenCalledWith({
    intent: "add-server",
    pairedEnvironmentId: newHub,
  });
  expect(harness.remove).not.toHaveBeenCalled();
  expect(harness.leave).toHaveBeenCalledOnce();
});

it("ignores a result for a route whose expected environment has changed", async () => {
  using screen = setup({ routeFor: EnvironmentId.make("first-hub") });
  const pending = Promise.withResolvers<Result>();
  harness.connect.mockReturnValueOnce(pending.promise);
  screen.edit("Address", "https://pairing.invalid");
  await screen.submit();
  screen.rerender({ routeFor: EnvironmentId.make("second-hub") });
  await act(async () => {
    pending.resolve(AsyncResult.success(EnvironmentId.make("first-hub")));
    await pending.promise;
  });
  expect(harness.remember).not.toHaveBeenCalled();
  expect(harness.remove).not.toHaveBeenCalled();
  expect(harness.leave).not.toHaveBeenCalled();
});

it("shows unsupported-client failures in their dialog without claiming the hub", async () => {
  using screen = setup();
  harness.connect.mockResolvedValueOnce(
    AsyncResult.failure(
      Cause.fail(Object.assign(new Error("Upgrade the client."), { reason: "unsupported" })),
    ),
  );
  screen.edit("Address", "https://pairing.invalid");
  await screen.submit();
  expect(harness.alert).toHaveBeenCalledWith("Client not supported", "Upgrade the client.");
  expect(screen.container.textContent).not.toContain("Upgrade the client.");
  expect(harness.remember).not.toHaveBeenCalled();
  expect(harness.remove).not.toHaveBeenCalled();
  expect(harness.leave).not.toHaveBeenCalled();
});

it("ignores a pairing success after the form unmounts", async () => {
  using screen = setup();
  const pending = Promise.withResolvers<Result>();
  harness.connect.mockReturnValueOnce(pending.promise);
  screen.edit("Address", "https://pairing.invalid");
  await screen.submit();
  screen.unmount();
  await act(async () => {
    pending.resolve(AsyncResult.success(EnvironmentId.make("new-hub")));
    await pending.promise;
  });
  expect(harness.remember).not.toHaveBeenCalled();
  expect(harness.remove).not.toHaveBeenCalled();
  expect(harness.leave).not.toHaveBeenCalled();
});

it("forwards the expected environment identity and leaves the hub alone when pairing is denied", async () => {
  const expected = EnvironmentId.make("expected-hub");
  using screen = setup({ routeFor: expected });
  screen.edit("Address", "https://other.invalid");
  harness.connect.mockResolvedValueOnce(failure("Environment identity does not match."));
  await screen.submit();
  expect(harness.connect).toHaveBeenCalledWith("https://other.invalid", expected);
  expect(screen.container.textContent).toContain("Environment identity does not match.");
  expect(harness.remember).not.toHaveBeenCalled();
  expect(harness.remove).not.toHaveBeenCalled();
  expect(harness.leave).not.toHaveBeenCalled();
});

it.each(["1", "true"])(
  "rejects production deep-link prefill and auto-pairing with %s",
  (autoConnect) => {
    using screen = setup({
      pairingUrl: "https://untrusted.invalid#token=example-code",
      autoConnect,
    });
    expect(
      screen.container.querySelector<HTMLInputElement>('input[aria-label="Address"]')?.value,
    ).toBe("");
    expect(
      screen.container.querySelector<HTMLInputElement>('input[aria-label="Code"]')?.value,
    ).toBe("");
    expect(harness.connect).not.toHaveBeenCalled();
  },
);

it("persists a newly paired hub before removing the old hub and leaving", async () => {
  using screen = setup();
  const remembered = Promise.withResolvers<void>();
  const newHub = EnvironmentId.make("new-hub");
  harness.connect.mockResolvedValueOnce(AsyncResult.success(newHub));
  harness.remember.mockReturnValueOnce(remembered.promise);
  screen.edit("Address", "https://pairing.invalid");
  await screen.submit();
  expect(harness.remove).not.toHaveBeenCalled();
  await act(async () => {
    remembered.resolve();
    await remembered.promise;
  });
  expect(harness.remember).toHaveBeenCalledWith({
    intent: "change-hub",
    pairedEnvironmentId: newHub,
  });
  expect(harness.remove).toHaveBeenCalledWith("old-hub");
  expect(harness.leave).toHaveBeenCalledOnce();
});

// P0-02.2 (GOAT 1 #3633): removing the old hub also removes machines reached only through it, with their drafts and
// unsent messages, so Change hub asks first and keeps the old hub when the person declines.
it("asks before removing an old hub that a machine is reached only through, and keeps it when declined", async () => {
  const { environmentCatalog } = await import("../../connection/catalog");
  const { appAtomRegistry } = await import("../../state/atom-registry");
  const { HubProxyConnectionProfile, HubProxyConnectionTarget, RelayConnectionTarget } = await import(
    "@goat2/client-runtime/connection"
  );
  const Option = await import("effect/Option");
  const oldHub = EnvironmentId.make("old-hub");
  const studio = EnvironmentId.make("studio");
  // The mocked catalog atom is a writable Atom.make; the real type only exposes reads.
  const catalogAtom = environmentCatalog.catalogValueAtom as never;
  const empty = appAtomRegistry.get(catalogAtom);
  appAtomRegistry.set(catalogAtom, {
    isReady: true,
    entries: new Map([
      [oldHub, { target: new RelayConnectionTarget({ environmentId: oldHub, label: "Old hub" }), profile: Option.none(), enabled: true }],
      [
        studio,
        {
          target: new HubProxyConnectionTarget({ environmentId: studio, label: "Studio", connectionId: "hub:old-hub:studio" }),
          profile: Option.some(
            new HubProxyConnectionProfile({
              connectionId: "hub:old-hub:studio",
              environmentId: studio,
              label: "Studio",
              hubEnvironmentId: oldHub,
              hubConnectionId: "primary",
              nodeId: "studio",
            }),
          ),
          enabled: true,
        },
      ],
    ]),
  } as never);
  harness.confirm.mockImplementationOnce((request: { onCancel?: () => void }) => request.onCancel?.());
  try {
    using screen = setup();
    harness.connect.mockResolvedValueOnce(AsyncResult.success(EnvironmentId.make("new-hub")));
    harness.remember.mockResolvedValueOnce(undefined);
    screen.edit("Address", "https://pairing.invalid");
    await screen.submit();
    await act(async () => {});
    expect(harness.confirm).toHaveBeenCalledOnce();
    const request = harness.confirm.mock.calls[0]?.[0] as { title: string; message: string; cancelText: string };
    expect(request.title).toBe("Remove Old hub?");
    expect(request.message).toContain("Studio is reached only through Old hub");
    expect(request.message).toContain("drafts and unsent messages");
    expect(request.cancelText).toBe("Keep Old hub");
    expect(harness.remove).not.toHaveBeenCalled();
    expect(harness.leave).toHaveBeenCalledOnce();
  } finally {
    appAtomRegistry.set(catalogAtom, empty as never);
  }
});

it("keeps the form open with a completion error when the old hub cannot be removed", async () => {
  using screen = setup();
  harness.connect.mockResolvedValueOnce(AsyncResult.success(EnvironmentId.make("new-hub")));
  harness.remove.mockResolvedValueOnce(failure("Hub removal failed"));
  screen.edit("Address", "https://pairing.invalid");
  await screen.submit();
  expect(screen.container.textContent).toContain("couldn't remove Old hub");
  expect(harness.leave).not.toHaveBeenCalled();
});

it("fills both fields from a pasted pairing link and preserves code on address edits", () => {
  using screen = setup();
  screen.edit("Code", "manual-code");
  screen.edit("Address", "  http://100.82.53.91:3773/pair#token=test-pairing-code\n");
  const address = screen.container.querySelector<HTMLInputElement>('input[aria-label="Address"]');
  const code = screen.container.querySelector<HTMLInputElement>('input[aria-label="Code"]');
  expect(address?.value).toBe("http://100.82.53.91:3773");
  expect(code?.value).toBe("test-pairing-code");
  screen.edit("Code", "replacement-code");
  screen.edit("Address", "100.82.53.92:3773");
  expect(address?.value).toBe("100.82.53.92:3773");
  expect(code?.value).toBe("replacement-code");
});

registerPenPairingScreenTests({ setup, harness, MockPenPairingBusyError });

it("dismisses the keyboard on drag and relies on automatic content insets without double-padding the header", () => {
  using screen = setup();
  harness.headerHeight = 72;
  screen.rerender();
  expect(harness.scrollProps).toMatchObject({
    contentInsetAdjustmentBehavior: "automatic",
    keyboardDismissMode: "on-drag",
    contentContainerStyle: expect.objectContaining({ paddingTop: 8 }),
  });
});

it("opens the iOS pairing sheet without a header height context and avoids manual double top padding", () => {
  using screen = setup();
  expect(screen.container.textContent).not.toContain("Couldn't find the header height");
  expect(harness.scrollProps).toMatchObject({
    contentInsetAdjustmentBehavior: "automatic",
    contentContainerStyle: expect.objectContaining({ paddingTop: 8 }),
  });
});
