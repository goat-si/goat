import { EnvironmentSupervisor } from "@goat2/client-runtime/connection";
import type * as Socket from "effect/socket/Socket";
import { vi } from "vite-plus/test";
import { attachMobileProactiveSocket } from "./proactiveClient";

// Unit fixtures simulate only the runtime notifications. mobilePoolOwner.session.test
// drives the real supervisor, driver and subscription over synthetic host sockets.
export function attachTestSocket(socket: Socket.WebSocketLike, id: string) {
  const observe = vi.spyOn(EnvironmentSupervisor, "observePenSocket");
  try {
    attachMobileProactiveSocket(socket, id);
    const observer = observe.mock.calls[0]![1];
    return {
      apply(scopes?: readonly string[]) {
        observer.identified(id, scopes);
        observer.apply();
      },
      status(frame: unknown) {
        observer.status(frame as Parameters<typeof observer.status>[0]);
      },
      retire: observer.retire,
    };
  } finally {
    observe.mockRestore();
  }
}
