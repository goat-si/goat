import { describe, expect, it } from "vitest";
import { HOST_FRAME_MAX_BYTES } from "@goat2/contracts-rs";
import {
  CLIENT_FRAME_MAX_BYTES,
  HOST_SILENCE_TIMEOUT_MS,
  HOST_TYPES,
  PHONE_WIRE_PROTOCOL_VERSION,
  TERMINAL_INPUT_OVERFLOW,
  decodePhoneHello,
  exceedsClientFrameLimit,
  exceedsHostFrameLimit,
  exceedsUtf8ByteLimit,
  type ClientRequestCommandBody,
  type ReadBody,
  type SubscribeBody,
} from "./wire.ts";

describe("wire constants and HOST_TYPES", () => {
  it("exports expected protocol constants and recognizes host frames excluding phone_hello", () => {
    expect(PHONE_WIRE_PROTOCOL_VERSION).toBe(1);
    expect(CLIENT_FRAME_MAX_BYTES).toBe(8 * 1024 * 1024);
    expect(HOST_SILENCE_TIMEOUT_MS).toBe(90_000);
    expect(TERMINAL_INPUT_OVERFLOW).toContain("input dropped");

    expect(HOST_TYPES.has("host_status")).toBe(true);
    expect(HOST_TYPES.has("thread_event")).toBe(true);
    expect(HOST_TYPES.has("appearance_updated")).toBe(true);
    expect(HOST_TYPES.has("external_jobs")).toBe(true);
    // Retired frames (devlog 2026-12-09-unwired-frames-ratchet-lock): no longer dispatched.
    expect(HOST_TYPES.has("bot_proposal_changed")).toBe(false);
    expect(HOST_TYPES.has("launch_fold")).toBe(false);
    expect(HOST_TYPES.has("live_view_control_changed")).toBe(true);
    expect(HOST_TYPES.has("phone_hello")).toBe(false);
    expect(HOST_TYPES.has("unknown_future_frame")).toBe(false);
  });

  it("narrows strict command, read, and subscribe bodies at compile time", () => {
    const cmd: ClientRequestCommandBody<"rename_thread"> = {
      type: "rename_thread",
      threadId: "t1",
      title: "Renamed",
    };
    const read: ReadBody<"read_page"> = {
      type: "read_page",
      threadId: "t1",
      before: 10,
      limit: 5,
    };
    const sub: SubscribeBody<"subscribe_host_status"> = {
      type: "subscribe_host_status",
    };
    expect([cmd.type, read.type, sub.type]).toEqual([
      "rename_thread",
      "read_page",
      "subscribe_host_status",
    ]);
  });
});

describe("UTF-8 frame byte limit checks", () => {
  it("matches exact byte boundaries for ASCII, 3-byte CJK, 4-byte surrogate pairs, and lone surrogates", () => {
    expect(exceedsUtf8ByteLimit("a".repeat(10), 10)).toBe(false);
    expect(exceedsUtf8ByteLimit("a".repeat(11), 10)).toBe(true);

    // 3-byte BMP characters (U+AC00)
    expect(exceedsUtf8ByteLimit("가".repeat(3), 9)).toBe(false);
    expect(exceedsUtf8ByteLimit("가".repeat(3), 8)).toBe(true);

    // 4-byte surrogate pair (2 UTF-16 units -> 4 UTF-8 bytes)
    const emoji = "😀";
    expect(emoji.length).toBe(2);
    expect(exceedsUtf8ByteLimit(emoji.repeat(2), 8)).toBe(false);
    expect(exceedsUtf8ByteLimit(emoji.repeat(2), 7)).toBe(true);

    // Lone surrogates encode as U+FFFD (3 UTF-8 bytes each)
    const loneHigh = "\uD800";
    const loneLow = "\uDC00";
    expect(exceedsUtf8ByteLimit(loneHigh, 3)).toBe(false);
    expect(exceedsUtf8ByteLimit(loneHigh, 2)).toBe(true);
    expect(exceedsUtf8ByteLimit(loneHigh + loneLow, 4)).toBe(false); // valid pair -> 4 bytes
    expect(exceedsUtf8ByteLimit(loneLow + loneHigh, 6)).toBe(false); // two lone surrogates -> 6 bytes
    expect(exceedsUtf8ByteLimit(loneLow + loneHigh, 5)).toBe(true);
  });

  it("checks exact 8 MiB host and client frame limits", () => {
    const exactAsciiHost = "x".repeat(HOST_FRAME_MAX_BYTES);
    expect(exceedsHostFrameLimit(exactAsciiHost)).toBe(false);
    expect(exceedsHostFrameLimit(exactAsciiHost + "x")).toBe(true);

    const exactAsciiClient = "y".repeat(CLIENT_FRAME_MAX_BYTES);
    expect(exceedsClientFrameLimit(exactAsciiClient)).toBe(false);
    expect(exceedsClientFrameLimit(exactAsciiClient + "y")).toBe(true);

    // Multibyte boundary around 8 MiB: 3 bytes per char, fits in length <= maxBytes but exceeds in UTF-8 bytes.
    const multiCount = Math.floor(HOST_FRAME_MAX_BYTES / 3);
    const rem = HOST_FRAME_MAX_BYTES - multiCount * 3;
    const exactMulti = "가".repeat(multiCount) + "a".repeat(rem);
    expect(exceedsHostFrameLimit(exactMulti)).toBe(false);
    expect(exceedsHostFrameLimit(exactMulti + "a")).toBe(true);
  });
});

describe("decodePhoneHello", () => {
  const validHello = {
    type: "phone_hello",
    environmentId: "dev-1.a_b",
    label: "  Mac Studio  ",
    phoneId: "abcdefghijklmnopqrstuvwxyz",
    hello: {
      protocolVersion: 2,
      minProtocolVersion: 1,
      capabilities: ["push/1"],
      hostVersion: " 2.0.0 ",
    },
  };

  it("validates serde rules, trims clean text, and accepts scopes and trustLevel", () => {
    expect(decodePhoneHello(validHello)).toEqual({
      type: "phone_hello",
      environmentId: "dev-1.a_b",
      label: "Mac Studio",
      phoneId: "abcdefghijklmnopqrstuvwxyz",
      hello: {
        protocolVersion: 2,
        minProtocolVersion: 1,
        capabilities: ["push/1"],
        hostVersion: "2.0.0",
      },
    });

    expect(
      decodePhoneHello({
        ...validHello,
        trustLevel: "owner",
        scopes: ["thread:read", "thread:write"],
      }),
    ).toMatchObject({
      trustLevel: "owner",
      scopes: ["thread:read", "thread:write"],
    });

    // Reject invalid fields
    for (const bad of [
      { environmentId: "-bad" },
      { environmentId: "a".repeat(257) },
      { phoneId: "short" },
      { phoneId: "ABCDEFGHIJKLMNOPQRSTUVWXYZ" },
      { label: "   " },
      { label: "line\nbreak" },
      { label: "a".repeat(257) },
      { hello: { ...validHello.hello, minProtocolVersion: 3 } },
      { hello: { ...validHello.hello, protocolVersion: -1 } },
      { hello: { ...validHello.hello, capabilities: [1] } },
      { trustLevel: "guest" },
      { scopes: ["nocolon"] },
      { scopes: ["a:b", "a:b"] },
      { scopes: Array.from({ length: 65 }, (_, i) => `scope:item${i}`) },
    ]) {
      expect(decodePhoneHello({ ...validHello, ...bad }), JSON.stringify(bad)).toBeUndefined();
    }
  });

  it("reads optional push advertisement tolerantly and enforces entitlement bounds", () => {
    const withPush = decodePhoneHello({
      ...validHello,
      push: {
        baseUrl: "https://push.example.test",
        accountId: "acct-1",
        entitlement: "eyJhbGciOiJFUzI1NiJ9.payload.sig_1-2",
        ignoredExtra: 42,
      },
    });
    expect(withPush?.push).toEqual({
      baseUrl: "https://push.example.test",
      accountId: "acct-1",
      entitlement: "eyJhbGciOiJFUzI1NiJ9.payload.sig_1-2",
    });

    // Bad entitlement is dropped while keeping push baseUrl/accountId
    const badEntitlement = decodePhoneHello({
      ...validHello,
      push: {
        baseUrl: "https://push.example.test",
        accountId: "acct-1",
        entitlement: "bad token with space",
      },
    });
    expect(badEntitlement?.push).toEqual({
      baseUrl: "https://push.example.test",
      accountId: "acct-1",
    });

    const oversizedEntitlement = decodePhoneHello({
      ...validHello,
      push: {
        baseUrl: "https://push.example.test",
        accountId: "acct-1",
        entitlement: "a".repeat(8193),
      },
    });
    expect(oversizedEntitlement?.push).toEqual({
      baseUrl: "https://push.example.test",
      accountId: "acct-1",
    });

    // Malformed push object is dropped tolerantly without rejecting hello
    const malformedPush = decodePhoneHello({
      ...validHello,
      push: { baseUrl: "", accountId: "acct-1" },
    });
    expect(malformedPush).toBeDefined();
    expect("push" in malformedPush!).toBe(false);
  });
});
