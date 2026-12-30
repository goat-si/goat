#!/usr/bin/env node
// Local Chrome Native Messaging stdio host for @goat2/chrome-extension CWS review, over Chrome's 4-byte length prefix
// and UTF-8 JSON. It pairs with the extension and answers heartbeats, so the popup shows ON. The E2E suites run the
// real host instead (bridge-harness.ts).
import * as crypto from "node:crypto";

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

runStandaloneReviewerMode();
