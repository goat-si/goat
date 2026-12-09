import { HOST_FRAME_MAX_BYTES } from "@goat2/contracts-rs";
import { describe, expect, it } from "vitest";
import { acceptPhoneHello, createPhoneHandshake, parseInboundFrame, type RawHostFrame } from "./handshake.ts";

const phoneHello = (protocolVersion: number, minProtocolVersion: number) => ({
  type: "phone_hello",
  environmentId: "machine-1",
  label: "Studio",
  phoneId: "abcdefghijklmnopqrstuvwxyz",
  hello: { protocolVersion, minProtocolVersion, capabilities: ["push/1"], hostVersion: "2.0.0" },
});

describe("parseInboundFrame", () => {
  it("accepts a JSON object with a string type", () => {
    expect(parseInboundFrame(JSON.stringify({ type: "ping", at: "now" }))).toEqual({
      ok: true,
      frame: { type: "ping", at: "now" },
    });
  });

  it("names why a message is not a host frame", () => {
    expect(parseInboundFrame(new ArrayBuffer(4))).toEqual({ ok: false, reason: "not_text" });
    expect(parseInboundFrame("{not json")).toEqual({ ok: false, reason: "invalid_json" });
    for (const raw of ["null", "[]", '"ping"', "3", '{"type":1}', "{}"]) {
      expect(parseInboundFrame(raw)).toEqual({ ok: false, reason: "not_object" });
    }
  });

  it("refuses a message over the host frame cap, measured in UTF-8 bytes", () => {
    expect(parseInboundFrame("x".repeat(HOST_FRAME_MAX_BYTES + 1))).toEqual({ ok: false, reason: "too_large" });
    // 3 bytes per character: a third of the cap in characters already passes it.
    expect(parseInboundFrame("\u20ac".repeat(Math.floor(HOST_FRAME_MAX_BYTES / 3) + 1))).toEqual({
      ok: false,
      reason: "too_large",
    });
  });
});

describe("acceptPhoneHello", () => {
  it("accepts a host this phone can speak to, including a newer one that still supports v1", () => {
    const accepted = acceptPhoneHello(phoneHello(1, 1));
    expect(accepted.ok && accepted.hello.phoneId).toBe("abcdefghijklmnopqrstuvwxyz");
    expect(acceptPhoneHello(phoneHello(3, 1)).ok).toBe(true);
  });

  it("distinguishes hosts that are too old or too new", () => {
    expect(acceptPhoneHello(phoneHello(0, 0))).toEqual({ ok: false, reason: "server_too_old" });
    expect(acceptPhoneHello(phoneHello(2, 2))).toEqual({ ok: false, reason: "server_too_new" });
    expect(acceptPhoneHello(phoneHello(2, 2), 2).ok).toBe(true);
  });

  it("refuses anything else as not_phone_hello", () => {
    expect(acceptPhoneHello({ type: "ping", at: "now" })).toEqual({ ok: false, reason: "not_phone_hello" });
    expect(acceptPhoneHello({ ...phoneHello(1, 1), phoneId: "short" })).toEqual({ ok: false, reason: "not_phone_hello" });
    expect(acceptPhoneHello(phoneHello(1, 2))).toEqual({ ok: false, reason: "not_phone_hello" });
  });
});

describe("createPhoneHandshake", () => {
  const frame = (value: object) => value as RawHostFrame;

  it("moves from waiting to hello, then dispatches known frames and drops unknown ones", () => {
    const handshake = createPhoneHandshake();
    expect(handshake.hello()).toBeUndefined();
    const first = handshake.receive(frame(phoneHello(1, 1)));
    expect(first.kind).toBe("hello");
    expect(handshake.hello()?.environmentId).toBe("machine-1");
    expect(handshake.receive(frame({ type: "ping", at: "now" }))).toEqual({ kind: "frame" });
    expect(handshake.receive(frame({ type: "frame_from_a_newer_host" }))).toEqual({ kind: "unknown" });
  });

  it("refuses a first frame that is not phone_hello, and keeps refusing", () => {
    const handshake = createPhoneHandshake();
    expect(handshake.receive(frame({ type: "ping", at: "now" }))).toEqual({ kind: "refused", reason: "not_phone_hello" });
    expect(handshake.hello()).toBeUndefined();
  });

  it("refuses a version mismatch without recording the hello", () => {
    const handshake = createPhoneHandshake(1);
    expect(handshake.receive(frame(phoneHello(2, 2)))).toEqual({ kind: "refused", reason: "server_too_new" });
    expect(handshake.hello()).toBeUndefined();
  });

  it("refuses a second phone_hello on the same socket", () => {
    const handshake = createPhoneHandshake();
    handshake.receive(frame(phoneHello(1, 1)));
    expect(handshake.receive(frame(phoneHello(1, 1)))).toEqual({ kind: "refused", reason: "duplicate_hello" });
  });
});
