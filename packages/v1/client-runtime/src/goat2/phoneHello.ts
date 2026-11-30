import type * as Socket from "effect/socket/Socket";
import { decodePhoneHello } from "./frames.ts";
import { exceedsHostFrameLimit, PHONE_WIRE_PROTOCOL_VERSION } from "./wire.ts";

export interface PhoneIdentity {
  readonly environmentId: string;
  readonly label: string;
  readonly phoneId: string;
}

/**
 * Reads the phone router's first frame on an open or opening socket and validates it as phone_hello with the same
 * rules as the session (makeGoat2Wire): any other first frame, an unsupported protocol version, a close or the timeout
 * rejects. It never closes the socket: the caller owns it (M-A's pairing probe and pending-machine recovery).
 */
export function readPhoneHello(socket: Socket.WebSocketLike, options: { readonly timeoutMs?: number } = {}): Promise<PhoneIdentity> {
  return new Promise((resolve, reject) => {
    let done = false;
    const finish = (outcome: () => void) => {
      if (done) return;
      done = true;
      clearTimeout(timer);
      socket.removeEventListener("message", onMessage);
      socket.removeEventListener("close", onClose);
      socket.removeEventListener("error", onError);
      // A throwing check must still settle the promise: the listeners and timer are gone by now.
      try { outcome(); } catch (error) { reject(error instanceof Error ? error : new Error(String(error))); }
    };
    const onMessage = (event: Socket.WebSocketEvent) => finish(() => {
      if (typeof event.data !== "string") return reject(new Error("Expected phone_hello as a text frame"));
      if (exceedsHostFrameLimit(event.data)) return reject(new Error("phone_hello exceeds the host frame limit"));
      let raw: unknown;
      try { raw = JSON.parse(event.data); } catch { return reject(new Error("phone_hello is not JSON")); }
      const hello = decodePhoneHello(raw);
      if (!hello) return reject(new Error("Expected phone_hello as the first frame"));
      if (hello.hello.minProtocolVersion > PHONE_WIRE_PROTOCOL_VERSION) return reject(new Error("Unsupported host protocol version"));
      resolve({ environmentId: hello.environmentId, label: hello.label, phoneId: hello.phoneId });
    });
    const onClose = (event: Socket.WebSocketEvent) => finish(() => reject(new Error(`Socket closed before phone_hello (${event.code ?? 1006})`)));
    const onError = () => finish(() => reject(new Error("Socket error before phone_hello")));
    const timer = setTimeout(() => finish(() => reject(new Error("Timed out waiting for phone_hello"))), options.timeoutMs ?? 15_000);
    socket.addEventListener("message", onMessage);
    socket.addEventListener("close", onClose);
    socket.addEventListener("error", onError);
    if (socket.readyState >= 2) finish(() => reject(new Error("Socket already closed")));
  });
}
