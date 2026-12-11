import { describe, expect, it } from "@effect/vitest";
import { Effect } from "effect";
import { utf8ByteLength } from "@goat2/client";
import { makeGoat2Wire, Goat2WireError } from "./wire.ts";
import { readPhoneHello } from "@goat2/client/phone-hello";
import { makeHostDouble } from "./testing/hostDouble.ts";

const MiB8 = 8 * 1024 * 1024;

describe("Hermes without TextEncoder", () => {
  it("counts UTF-8 bytes like TextEncoder", () => {
    for (const text of ["", "abc", "é", "한글", "😀", "a\uD800b", "\uDC00", "x😀é한"]) {
      expect(utf8ByteLength(text)).toBe(new TextEncoder().encode(text).byteLength);
    }
  });
  it("runs the hello, sends and byte caps with no TextEncoder global", async () => {
    const saved = globalThis.TextEncoder;
    // discipline-allow: suppression-reason lifted GOAT 1 test moved unchanged from packages/v1 (Stage 3 PR-4)
    // @ts-expect-error Hermes may not define it
    delete globalThis.TextEncoder;
    try {
      expect(globalThis.TextEncoder).toBeUndefined();
      const hello = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
        const host = makeHostDouble();
        const wire = yield* makeGoat2Wire(host.socket, { newId: () => "id" });
        const hello = yield* wire.hello;
        yield* wire.send({ type: "pong", at: "now" } as never);
        // 3-byte characters: under 8 Mi UTF-16 units, over 8 MiB of UTF-8
        const tooBig = yield* Effect.flip(wire.send({ type: "terminal_input", terminalId: "x", data: "한".repeat(MiB8 / 3 + 1) } as never));
        return { hello, tooBig };
      })));
      expect(hello.hello.phoneId).toBe("abcdefghijklmnopqrstuvwxyz");
      expect(hello.tooBig).toBeInstanceOf(Goat2WireError);
      const big = makeHostDouble({ hello: { type: "phone_hello", environmentId: "e", label: "한".repeat(MiB8 / 3 + 1), phoneId: "abcdefghijklmnopqrstuvwxyz", hello: { protocolVersion: 1, minProtocolVersion: 1, capabilities: [], hostVersion: "v" } } });
      await expect(readPhoneHello(big.socket, { timeoutMs: 2000 })).rejects.toThrow("exceeds");
      await expect(readPhoneHello(makeHostDouble().socket, { timeoutMs: 2000 })).resolves.toMatchObject({ phoneId: "abcdefghijklmnopqrstuvwxyz" });
    } finally {
      globalThis.TextEncoder = saved;
    }
  });
});
