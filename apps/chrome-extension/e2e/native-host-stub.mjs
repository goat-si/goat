#!/usr/bin/env node
// Local Chrome Native Messaging stdio host stub for @goat2/chrome-extension E2E & CWS review.
//
// Protocol: Chrome Native Messaging 4-byte little-endian uint32 length prefix + UTF-8 JSON.
// - When GOAT2_E2E_CTRL_PORT is set, relays framed JSON messages to/from the local loopback
//   E2E controller over 127.0.0.1 NDJSON TCP.
// - When run standalone (for manual CWS reviewer testing), performs the 4-step mutual
//   HMAC-SHA256 handshake locally and replies to heartbeats so the extension popup shows ON.
import * as crypto from "node:crypto";
import * as net from "node:net";

const MAX_STDIO_FRAME_BYTES = 8 * 1024 * 1024;
const PROTOCOL_VERSION = 1;

function writeNativeMessage(rawJson) {
  const payload = Buffer.from(rawJson, "utf8");
  const header = Buffer.alloc(4);
  header.writeUInt32LE(payload.length, 0);
  process.stdout.write(Buffer.concat([header, payload]));
}

function startNativeReader(onMessage, onEnd) {
  let buf = Buffer.alloc(0);
  process.stdin.on("data", (chunk) => {
    buf = Buffer.concat([buf, chunk]);
    while (buf.length >= 4) {
      const len = buf.readUInt32LE(0);
      if (len === 0 || len > MAX_STDIO_FRAME_BYTES) {
        process.stderr.write(`native-host-stub: invalid frame length ${len}\n`);
        process.exit(1);
      }
      if (buf.length < 4 + len) {
        break;
      }
      const msg = buf.subarray(4, 4 + len).toString("utf8");
      buf = buf.subarray(4 + len);
      onMessage(msg);
    }
  });
  process.stdin.on("end", onEnd);
  process.stdin.on("error", onEnd);
}

function base64UrlEncode(bytes) {
  return Buffer.from(bytes)
    .toString("base64")
    .replace(/\+/g, "-")
    .replace(/\//g, "_")
    .replace(/=+$/g, "");
}

function deriveHmacTag(pairKeyBytes, ctx, role) {
  const msg = `goat2-chrome-bridge-v1|${ctx.extensionId}|${ctx.instanceId}|${ctx.clientNonce}|${ctx.serverNonce}|${ctx.epoch}|${role}`;
  const digest = crypto.createHmac("sha256", pairKeyBytes).update(msg, "utf8").digest();
  return base64UrlEncode(digest);
}

function runStandaloneReviewerMode() {
  const pairKeyBytes = crypto.randomBytes(32);
  const pairKeyEncoded = base64UrlEncode(pairKeyBytes);
  let ctx = null;

  startNativeReader(
    (raw) => {
      let msg;
      try {
        msg = JSON.parse(raw);
      } catch {
        return;
      }
      if (msg.t === "hello") {
        const serverNonce = base64UrlEncode(crypto.randomBytes(32));
        const epoch = "1";
        ctx = {
          extensionId: String(msg.extensionId ?? ""),
          instanceId: String(msg.instanceId ?? ""),
          clientNonce: String(msg.clientNonce ?? ""),
          serverNonce,
          epoch,
        };
        writeNativeMessage(
          JSON.stringify({
            v: PROTOCOL_VERSION,
            t: "auth.challenge",
            hostVersion: "0.1.0-stub",
            epoch,
            serverNonce,
            issuedAtMs: Date.now(),
            expiresInMs: 10_000,
            negotiatedCapabilities: Array.isArray(msg.capabilities) ? msg.capabilities : [],
            bootstrapPairKey: pairKeyEncoded,
          }),
        );
        return;
      }
      if (msg.t === "auth.response" && ctx !== null) {
        const expectedSession = deriveHmacTag(pairKeyBytes, ctx, "session");
        const expectedClient = deriveHmacTag(pairKeyBytes, ctx, "client");
        if (msg.sessionId !== expectedSession || msg.clientProof !== expectedClient) {
          writeNativeMessage(
            JSON.stringify({
              v: PROTOCOL_VERSION,
              t: "auth.error",
              code: "invalid_proof",
              message: "Client HMAC verification failed.",
            }),
          );
          return;
        }
        const serverProof = deriveHmacTag(pairKeyBytes, ctx, "server");
        writeNativeMessage(
          JSON.stringify({
            v: PROTOCOL_VERSION,
            t: "auth.ok",
            epoch: ctx.epoch,
            sessionId: expectedSession,
            profileKey: `stub-${ctx.instanceId.slice(0, 8)}`,
            serverProof,
            maxHostFrameBytes: 900_000,
            chunkThresholdBytes: 786_432,
          }),
        );
        return;
      }
      if (msg.t === "ping" && ctx !== null) {
        writeNativeMessage(
          JSON.stringify({
            v: PROTOCOL_VERSION,
            t: "pong",
            ts: typeof msg.ts === "number" ? msg.ts : Date.now(),
            epoch: ctx.epoch,
          }),
        );
      }
    },
    () => {
      process.exit(0);
    },
  );
}

function runControllerBridgeMode(port, token) {
  const socket = net.createConnection({ host: "127.0.0.1", port });
  socket.setNoDelay(true);

  const pendingToCtrl = [];
  let connected = false;

  socket.on("connect", () => {
    connected = true;
    socket.write(`${JSON.stringify({ kind: "hello", token })}\n`);
    while (pendingToCtrl.length > 0) {
      const line = pendingToCtrl.shift();
      if (line !== undefined) {
        socket.write(`${line}\n`);
      }
    }
  });

  let ctrlBuffer = "";
  socket.on("data", (chunk) => {
    ctrlBuffer += chunk.toString("utf8");
    let idx = ctrlBuffer.indexOf("\n");
    while (idx !== -1) {
      const line = ctrlBuffer.slice(0, idx);
      ctrlBuffer = ctrlBuffer.slice(idx + 1);
      if (line.length > 0) {
        writeNativeMessage(line);
      }
      idx = ctrlBuffer.indexOf("\n");
    }
  });

  const shutdown = () => {
    try {
      socket.destroy();
    } catch {
      // Ignore socket close error.
    }
    process.exit(0);
  };

  socket.on("close", shutdown);
  socket.on("error", shutdown);

  startNativeReader((raw) => {
    if (connected) {
      socket.write(`${raw}\n`);
    } else {
      pendingToCtrl.push(raw);
    }
  }, shutdown);
}

const ctrlPortRaw = process.env["GOAT2_E2E_CTRL_PORT"];
const ctrlToken = process.env["GOAT2_E2E_CTRL_TOKEN"] ?? "";
const ctrlPort = ctrlPortRaw ? Number.parseInt(ctrlPortRaw, 10) : 0;

if (Number.isInteger(ctrlPort) && ctrlPort > 0) {
  runControllerBridgeMode(ctrlPort, ctrlToken);
} else {
  runStandaloneReviewerMode();
}
