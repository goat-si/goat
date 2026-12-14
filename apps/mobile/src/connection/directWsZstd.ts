import { CLIENT_WS_ZSTD_HEADER_LEN } from "@goat2/client/client-ws-zstd";
import { resolveClientCoreNative, type ClientCoreNative } from "./client-core";
import { CLIENT_WS_ZSTD_CAP, CLIENT_WS_ZSTD_DICT_CAP, readGrant, type ClientWsZstdMode } from "./transportNegotiation";

type NativeCodec = Pick<ClientCoreNative, "offerClientWsZstd" | "decodeClientWsZstd">;
const MAX_Z1_PAYLOAD_BYTES = 8 * 1024 * 1024;

/**
 * One raw WebSocket, after its peer advertises client_ws.zstd/1. The transport owns the
 * lifetime of this closure. Consume the matching grant synchronously before reading Z1.
 * Neither the current Go Pen socket nor the legacy Effect RPC protocol is a raw GOAT socket.
 */
export async function offerDirectWsZstd(
  socket: { readonly readyState: number; send(text: string): void },
  capabilities: readonly string[],
  reqId: string,
  load: () => Promise<NativeCodec | null> = resolveClientCoreNative,
) {
  // The host only echoes request ids up to 128 UTF-8 bytes. Use printable ASCII ids.
  if (!capabilities.includes(CLIENT_WS_ZSTD_CAP) || !/^[!-~]{1,128}$/.test(reqId)) return null;
  const native = await load();
  if (socket.readyState !== 1 || !native?.offerClientWsZstd || !native.decodeClientWsZstd) return null;
  const decode = native.decodeClientWsZstd.bind(native);
  const offer = [CLIENT_WS_ZSTD_CAP, CLIENT_WS_ZSTD_DICT_CAP];
  let pending = true;
  let mode: ClientWsZstdMode = "off";
  socket.send(native.offerClientWsZstd(reqId));
  return {
    consumeGrant(text: string): boolean {
      if (!pending) return false;
      const grant = readGrant(text, offer, reqId);
      if (grant.kind === "not-a-grant") return false;
      pending = false;
      if (grant.kind === "granted") mode = grant.zstd;
      return true;
    },
    decode(bytes: Uint8Array): string {
      if (mode === "off" || socket.readyState !== 1) throw new Error("client_ws.zstd/1 was not negotiated");
      if (bytes.byteLength > MAX_Z1_PAYLOAD_BYTES + CLIENT_WS_ZSTD_HEADER_LEN) {
        throw new Error("Z1 frame exceeds the wire limit");
      }
      return decode(bytes, mode);
    },
  };
}
