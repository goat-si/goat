import { vi } from "vite-plus/test";
import type { makeHostDouble } from "../../../../packages/client-runtime/src/goat2/testing/hostDouble.ts";
import type { RustPenNativeModule } from "./penTransportBridge";

// The Expo boundary owns the host listeners. The real adapter owns the Expo listeners.
export function roamingRustNative(
  openHost: (id: string) => ReturnType<typeof makeHostDouble>,
  write: (id: string, text: string) => void,
) {
  const listeners = new Map<string, (event: unknown) => void>();
  const sockets = new Map<string, { id: string; host: ReturnType<typeof makeHostDouble> }>();
  let unlisted = false;
  const native: RustPenNativeModule = {
    penTransportAvailable: () => true,
    addListener(name, listener) {
      if (listeners.has(name)) throw new Error("duplicate adapter listener");
      listeners.set(name, listener);
      return { remove: () => listeners.delete(name) };
    },
    penOpenSocket: vi.fn<RustPenNativeModule["penOpenSocket"]>(({ socketId, generation }) => {
      const key = { socketId, generation };
      if (unlisted) {
        listeners.get("onPenSocketClose")!({
          ...key, code: 4401, reason: "", clean: false, refusalReason: "unlisted",
        });
        return true;
      }
      const id = String(generation);
      const host = openHost(id);
      sockets.set(socketId, { id, host });
      const message = (event: { data?: unknown }) =>
        listeners.get("onPenSocketMessage")!({ ...key, data: event.data });
      const close = ({ code = 1006, reason = "" }: { code?: number; reason?: string }) => {
        host.socket.removeEventListener("message", message);
        host.socket.removeEventListener("close", close);
        sockets.delete(socketId);
        listeners.get("onPenSocketClose")!({ ...key, code, reason, clean: code === 1000 });
      };
      host.socket.addEventListener("message", message);
      host.socket.addEventListener("close", close);
      listeners.get("onPenSocketOpen")!({ ...key, path: "direct" });
      return true;
    }),
    penSendText: vi.fn((socketId: string, text: string) => {
      write(sockets.get(socketId)!.id, text);
      return true;
    }),
    penCloseSocket(socketId, code, reason) {
      sockets.get(socketId)!.host.socket.close(code, reason);
      return true;
    },
    penOfferSchemaBinary(socketId, reqId) {
      sockets.get(socketId)!.host.push({ type: "transport_negotiated", reqId, granted: [] });
      return true;
    },
    penSendSchemaBinary: () => { throw new Error("unexpected binary send"); },
    penSocketPath: () => "direct",
    penCancelOpen: vi.fn(() => true),
    penForgetRelayWinners: vi.fn(),
    penForgetNodeRelayWinner: vi.fn(),
    penForgetDirectAddrs: vi.fn(),
    penClearDirectAddrs: vi.fn(),
  };
  return { native, listeners, revoke: () => { unlisted = true; } };
}
