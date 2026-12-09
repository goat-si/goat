import type * as Socket from "effect/socket/Socket";
import {
  PHONE_WIRE_PROTOCOL_VERSION,
  acceptPhoneHello,
  parseInboundFrame,
  type InboundFrameRejection,
  type PhoneHelloRefusal,
} from "@goat2/client";

export interface PhoneIdentity {
  readonly environmentId: string;
  readonly label: string;
  readonly phoneId: string;
}

const NOT_A_FRAME: Record<InboundFrameRejection, string> = {
  not_text: "Expected phone_hello as a text frame",
  too_large: "phone_hello exceeds the host frame limit",
  invalid_json: "phone_hello is not JSON",
  not_object: "Expected phone_hello as the first frame",
};
const REFUSED: Record<PhoneHelloRefusal, string> = {
  not_phone_hello: "Expected phone_hello as the first frame",
  server_too_old: "This host is too old. Update GOAT on the host.",
  server_too_new: "This host requires a newer app. Update this app.",
};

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
      const parsed = parseInboundFrame(event.data);
      if (!parsed.ok) return reject(new Error(NOT_A_FRAME[parsed.reason]));
      const accepted = acceptPhoneHello(parsed.frame, PHONE_WIRE_PROTOCOL_VERSION);
      if (!accepted.ok) return reject(new Error(REFUSED[accepted.reason]));
      const { hello } = accepted;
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
