import { describe, expect, it, vi } from "vitest";
import { HOST_FRAME_MAX_BYTES } from "@goat2/contracts-rs";
import {
  CLIENT_WS_ZSTD_CAP,
  CLIENT_WS_ZSTD_DICT_BYTES,
  CLIENT_WS_ZSTD_DICT_CAP,
  CLIENT_WS_ZSTD_DICT_ID,
  CLIENT_WS_ZSTD_DICT_SHA256_16,
  loadClientWsZstdDict,
} from "@goat2/contracts-rs/client-ws-dict";
import {
  CLIENT_WS_ZSTD_HEADER_LEN,
  CLIENT_WS_ZSTD_MAGIC_0,
  CLIENT_WS_ZSTD_MAGIC_1,
  CLIENT_WS_ZSTD_TAG_DICT,
  CLIENT_WS_ZSTD_TAG_IDENTITY,
  CLIENT_WS_ZSTD_TAG_RAW,
  buildClientWsZstdOffer,
  createClientWsZstdCodec,
  decodeClientWsBinaryFrame,
  parseClientWsZstdNegotiated,
} from "./clientWsZstd.ts";
import { parseInboundWireMessage } from "./handshake.ts";
import { parseZstdDictionary, zstdDecompress } from "./zstdDecode.ts";

const B64_LOOKUP = new Int8Array(128).fill(-1);
{
  const alpha = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
  for (let i = 0; i < alpha.length; i++) B64_LOOKUP[alpha.charCodeAt(i)] = i;
}

function fromB64(b64: string): Uint8Array {
  const len = b64.length;
  let pad = 0;
  if (len >= 1 && b64.charCodeAt(len - 1) === 61) pad++;
  if (len >= 2 && b64.charCodeAt(len - 2) === 61) pad++;
  const outLen = ((len * 3) >> 2) - pad;
  const out = new Uint8Array(outLen);
  let o = 0;
  for (let i = 0; i < len; i += 4) {
    const c0 = B64_LOOKUP[b64.charCodeAt(i)] ?? 0;
    const c1 = B64_LOOKUP[b64.charCodeAt(i + 1)] ?? 0;
    const c2 = i + 2 < len && b64.charCodeAt(i + 2) !== 61 ? (B64_LOOKUP[b64.charCodeAt(i + 2)] ?? 0) : 0;
    const c3 = i + 3 < len && b64.charCodeAt(i + 3) !== 61 ? (B64_LOOKUP[b64.charCodeAt(i + 3)] ?? 0) : 0;
    const triple = (c0 << 18) | (c1 << 12) | (c2 << 6) | c3;
    if (o < outLen) out[o++] = (triple >>> 16) & 0xff;
    if (o < outLen) out[o++] = (triple >>> 8) & 0xff;
    if (o < outLen) out[o++] = triple & 0xff;
  }
  return out;
}

function encodeAscii(str: string): Uint8Array {
  const out = new Uint8Array(str.length);
  for (let i = 0; i < str.length; i++) out[i] = str.charCodeAt(i) & 0xff;
  return out;
}

function wrapZ1(tag: number, declaredLen: number, payload: Uint8Array, flags = 0): Uint8Array {
  const out = new Uint8Array(CLIENT_WS_ZSTD_HEADER_LEN + payload.length);
  out[0] = CLIENT_WS_ZSTD_MAGIC_0;
  out[1] = CLIENT_WS_ZSTD_MAGIC_1;
  out[2] = tag;
  out[3] = flags;
  out[4] = (declaredLen >>> 24) & 0xff;
  out[5] = (declaredLen >>> 16) & 0xff;
  out[6] = (declaredLen >>> 8) & 0xff;
  out[7] = declaredLen & 0xff;
  out.set(payload, CLIENT_WS_ZSTD_HEADER_LEN);
  return out;
}

describe("client_ws.zstd/1 dictionary & negotiation", () => {
  it("loads and parses the pinned 32 KiB formatted zstd dictionary", () => {
    const tsBytes = loadClientWsZstdDict();
    expect(tsBytes.length).toBe(CLIENT_WS_ZSTD_DICT_BYTES);
    expect(tsBytes.length).toBeLessThanOrEqual(32 * 1024);
    const parsed = parseZstdDictionary(tsBytes);
    expect(parsed.id).toBe(CLIENT_WS_ZSTD_DICT_ID);
    expect(parsed.content.length).toBeGreaterThan(20_000);
  });

  it("builds valid transport_negotiate offers and parses grants + dict mismatch fallback", () => {
    const offer = JSON.parse(buildClientWsZstdOffer("r1"));
    expect(offer).toEqual({
      type: "transport_negotiate",
      reqId: "r1",
      offer: [CLIENT_WS_ZSTD_CAP, CLIENT_WS_ZSTD_DICT_CAP],
    });
    expect(
      parseClientWsZstdNegotiated({
        type: "transport_negotiated",
        granted: [CLIENT_WS_ZSTD_CAP, CLIENT_WS_ZSTD_DICT_CAP],
        zstdDictHash: CLIENT_WS_ZSTD_DICT_SHA256_16,
      }),
    ).toEqual({ mode: "dict", dictMismatch: false });
    expect(
      parseClientWsZstdNegotiated({
        type: "transport_negotiated",
        granted: [CLIENT_WS_ZSTD_CAP],
      }),
    ).toEqual({ mode: "raw", dictMismatch: false });
    expect(
      parseClientWsZstdNegotiated({
        type: "transport_negotiated",
        granted: [],
        dictMismatch: true,
      }),
    ).toEqual({ mode: "off", dictMismatch: true });
    expect(
      parseClientWsZstdNegotiated({
        type: "transport_negotiated",
        granted: [CLIENT_WS_ZSTD_CAP, "dict:0000000000000000"],
      }),
    ).toEqual({ mode: "off", dictMismatch: true });
  });
});

describe("pure-TS RFC 8878 Zstandard decoder against real zstd vectors", () => {
  it("decodes real host_frame fixtures in dict, raw, and 0x00 identity modes", () => {
    const codec = createClientWsZstdCodec();
    for (const [name, vec] of Object.entries(CLIENT_WS_ZSTD_VECTORS.fixtures)) {
      const envDict = wrapZ1(CLIENT_WS_ZSTD_TAG_DICT, vec.len, fromB64(vec.dictB64));
      expect(codec.decodeBinary(envDict, "dict"), `dict ${name}`).toEqual({ ok: true, text: vec.text });

      const envRaw = wrapZ1(CLIENT_WS_ZSTD_TAG_RAW, vec.len, fromB64(vec.rawB64));
      expect(codec.decodeBinary(envRaw, "raw"), `raw ${name}`).toEqual({ ok: true, text: vec.text });

      const parsed = parseInboundWireMessage(envDict.buffer, (b) => {
        const d = codec.decodeBinary(b, "dict");
        return d.ok ? d.text : null;
      });
      expect(parsed).toEqual({ ok: true, frame: JSON.parse(vec.text) });
    }
    const idPayload = encodeAscii('{"type":"secret_reveal","value":"uncompressed-identity"}');
    const envId = wrapZ1(CLIENT_WS_ZSTD_TAG_IDENTITY, idPayload.length, idPayload);
    expect(codec.decodeBinary(envId, "dict")).toEqual({
      ok: true,
      text: '{"type":"secret_reveal","value":"uncompressed-identity"}',
    });
  });

  it("decodes multi-block (>128 KiB) multibyte Korean/emoji UTF-8, RLE + xxHash64 checksum, and 16 KiB dict frames", () => {
    const codec = createClientWsZstdCodec();

    const multiText = JSON.stringify({
      type: "vcs_diff",
      reqId: "r_multi",
      threadId: "thr_multi",
      patch: "+const msg = '안녕하세요 GOAT 2 🚀 multi-block';\n".repeat(2800),
    });
    expect(
      codec.decodeBinary(
        wrapZ1(CLIENT_WS_ZSTD_TAG_DICT, CLIENT_WS_ZSTD_VECTORS.multiBlockDict.len, fromB64(CLIENT_WS_ZSTD_VECTORS.multiBlockDict.b64)),
        "dict",
      ),
    ).toEqual({ ok: true, text: multiText });
    expect(
      codec.decodeBinary(
        wrapZ1(CLIENT_WS_ZSTD_TAG_RAW, CLIENT_WS_ZSTD_VECTORS.multiBlockRaw.len, fromB64(CLIENT_WS_ZSTD_VECTORS.multiBlockRaw.b64)),
        "raw",
      ),
    ).toEqual({ ok: true, text: multiText });

    const rleText = JSON.stringify({ type: "page", reqId: "r_rle", lines: ["A".repeat(40_000)] });
    expect(
      codec.decodeBinary(
        wrapZ1(CLIENT_WS_ZSTD_TAG_RAW, CLIENT_WS_ZSTD_VECTORS.rleChecksum.len, fromB64(CLIENT_WS_ZSTD_VECTORS.rleChecksum.b64)),
        "raw",
      ),
    ).toEqual({ ok: true, text: rleText });

    const page16Entries = Array.from({ length: 64 }, (_, i) => ({
      seq: i + 1,
      at: "2026-12-12T10:00:00Z",
      event: {
        type: "item.completed",
        runId: "run_01",
        item: {
          id: `it_${i}`,
          threadId: "thr_perf",
          status: "completed",
          type: "assistant_message",
          text: `Step ${i}: verified wire compression frame round-trip and decode speed.`,
        },
      },
    }));
    const page16Text = JSON.stringify({ type: "page", reqId: "p1", threadId: "thr_perf", lines: page16Entries });
    const page16Env = wrapZ1(
      CLIENT_WS_ZSTD_TAG_DICT,
      CLIENT_WS_ZSTD_VECTORS.page16Dict.len,
      fromB64(CLIENT_WS_ZSTD_VECTORS.page16Dict.b64),
    );
    expect(page16Env.length).toBeLessThan(CLIENT_WS_ZSTD_VECTORS.page16Dict.len / 4);
    expect(codec.decodeBinary(page16Env, "dict")).toEqual({ ok: true, text: page16Text });
    expect(HOST_FRAME_MAX_BYTES).toBe(8 * 1024 * 1024);
  });

  it("refuses zip bombs, >8 MiB windowLog, unnegotiated tags, bad headers, trailing bytes, and invalid UTF-8", () => {
    const codec = createClientWsZstdCodec();
    const bomb = fromB64(CLIENT_WS_ZSTD_VECTORS.zipBomb16MiB.b64);
    expect(bomb.length).toBeLessThan(32 * 1024);

    // 1. Header declares > 8 MiB: refused before decoding.
    expect(codec.decodeBinary(wrapZ1(CLIENT_WS_ZSTD_TAG_RAW, 16 * 1024 * 1024, bomb), "dict")).toEqual({
      ok: false,
      reason: "too_large",
    });
    // 2. Lying header declares 4 KiB while payload expands to 16 MiB: refused.
    expect(codec.decodeBinary(wrapZ1(CLIENT_WS_ZSTD_TAG_RAW, 4096, bomb), "dict")).toEqual({
      ok: false,
      reason: "bad_compression",
    });
    // 3. WindowLog = 24 (> 8 MiB window cap): refused.
    const bigWin = fromB64(CLIENT_WS_ZSTD_VECTORS.window24.b64);
    expect(() => zstdDecompress(bigWin, { maxOutputBytes: 16 * 1024 * 1024 })).toThrow(/window/i);
    // 4. Unnegotiated mode or dict tag in raw mode: refused.
    const okDict = wrapZ1(CLIENT_WS_ZSTD_TAG_DICT, 2, fromB64(CLIENT_WS_ZSTD_VECTORS.emptyObjDict.b64));
    expect(codec.decodeBinary(okDict, "off")).toEqual({ ok: false, reason: "not_negotiated" });
    expect(codec.decodeBinary(okDict, "raw")).toEqual({ ok: false, reason: "not_negotiated" });
    // 5. Invalid UTF-8 rejected fatally.
    expect(
      codec.decodeBinary(wrapZ1(CLIENT_WS_ZSTD_TAG_RAW, 4, fromB64(CLIENT_WS_ZSTD_VECTORS.invalidUtf8.b64)), "raw"),
    ).toEqual({
      ok: false,
      reason: "not_utf8",
    });
    // 6. Reserved flags, unknown tag, bad magic, trailing bytes rejected.
    expect(codec.decodeBinary(wrapZ1(CLIENT_WS_ZSTD_TAG_IDENTITY, 2, encodeAscii("{}"), 1), "dict")).toEqual({
      ok: false,
      reason: "invalid_header",
    });
    expect(codec.decodeBinary(wrapZ1(0x09, 2, encodeAscii("{}")), "dict")).toEqual({
      ok: false,
      reason: "invalid_header",
    });
    expect(decodeClientWsBinaryFrame(new Uint8Array([0x47, 0x53, 0x42, 0x31, 0, 0, 0, 0]), "dict")).toEqual({
      ok: false,
      reason: "invalid_header",
    });
    const valid = fromB64(CLIENT_WS_ZSTD_VECTORS.pingRaw.b64);
    const trailing = new Uint8Array(valid.length + 1);
    trailing.set(valid);
    trailing[valid.length] = 0x00;
    expect(codec.decodeBinary(wrapZ1(CLIENT_WS_ZSTD_TAG_RAW, 15, trailing), "raw")).toEqual({
      ok: false,
      reason: "bad_compression",
    });
  });
});

// Deterministic real-zstd golden vectors for pure-ESNext clientWsZstd.test.ts (no zstd CLI needed in CI).
const CLIENT_WS_ZSTD_VECTORS = {
  "fixtures": {
    "text_append.json": {
      "text": "{\"itemId\":\"example\",\"offset\":1,\"subId\":\"example\",\"text\":\"example\",\"threadId\":\"example\",\"type\":\"text_append\"}",
      "len": 108,
      "dictB64": "KLUv/QBY/QAAGHsxfQn8O+tIYpExGg/aagAxikHnPho7s1urgg9PFQ==",
      "rawB64": "KLUv/QBYTQIApAN7Iml0ZW1JZCI6ImV4YW1wbGUiLCJvZmZzZXQiOjEsInN1YnRleHRocmVhZHlwZSI6X2FwcGVuZCJ9BABQCTopRNOUyUCnng=="
    },
    "thread_event.json": {
      "text": "{\"line\":{\"at\":\"2026-11-28T10:00:00Z\",\"botId\":null,\"engine\":{\"providerInstanceId\":\"codex\",\"modelSelection\":{\"instanceId\":\"codex\",\"model\":\"example\"},\"runtimeMode\":\"auto\",\"cwd\":\"example\"},\"followUpMode\":\"steer\",\"kind\":\"bot\",\"parent\":null,\"projectId\":null,\"seq\":1,\"title\":\"example\",\"type\":\"thread.created\",\"v\":1},\"subId\":\"example\",\"threadId\":\"example\",\"type\":\"thread_event\"}",
      "len": 370,
      "dictB64": "KLUv/QBYFQIASHsuZXZlbnQifRP8BGoErk4wbKGVbJ8XXClKRd79s8iGib1txm6gE+9TihVlRYEEvnjLTrAKnIMqIt+7Fpy3wdqb",
      "rawB64": "KLUv/QBYlQYAAo8rIGBLmwOH+v838caV9UKT1lxCkQF6Fwwk1XaG0QIEACBcDW974giYKA1jbBzphNHqi/4SgEJ/C+v03cMaz3at8Ug7nEln0Oe2/SFn9KritGqrwej3L+MMFMqYJihFMlq3QU5f6cCXta15xobP3IIWd3qZkW66Np2dgF3pYvTiSpPTKnlqaJmWvKuV0OcU2o2MNS2tklXF6INz8pw8R4EAgjgORAByEKcXmZF+W8yMCwBJ4AAngqbZrcT4E4b5TTNlniFDqSw6KZmAUmubzdQe"
    },
    "cards_changed.json": {
      "text": "{\"type\":\"cards_changed\",\"subId\":\"cards\",\"cards\":[{\"appliedSeq\":1,\"botId\":null,\"cardSeq\":1,\"children\":{\"running\":1,\"total\":1},\"engine\":{\"providerInstanceId\":\"codex\",\"modelSelection\":{\"instanceId\":\"codex\",\"model\":\"example\"},\"runtimeMode\":\"auto\",\"cwd\":\"example\"},\"engineRef\":null,\"epoch\":\"example\",\"followUpMode\":\"steer\",\"id\":\"example\",\"kind\":\"bot\",\"needsYou\":null,\"parent\":null,\"projectId\":null,\"status\":\"idle\",\"title\":\"example\",\"updatedAt\":\"2026-11-28T10:00:00Z\",\"latestAnswerExcerpt\":\"example\",\"archivedAt\":null},{\"appliedSeq\":1,\"botId\":null,\"cardSeq\":2,\"children\":{\"running\":1,\"total\":1},\"engine\":{\"providerInstanceId\":\"codex\",\"modelSelection\":{\"instanceId\":\"codex\",\"model\":\"example\"},\"runtimeMode\":\"auto\",\"cwd\":\"example\"},\"engineRef\":null,\"epoch\":\"example\",\"followUpMode\":\"steer\",\"id\":\"second\",\"kind\":\"bot\",\"needsYou\":null,\"parent\":null,\"projectId\":null,\"status\":\"idle\",\"title\":\"example\",\"updatedAt\":\"2026-11-28T10:00:00Z\",\"latestAnswerExcerpt\":\"example\",\"archivedAt\":null}]}",
      "len": 977,
      "dictB64": "KLUv/QBYrQEAODJzZWNvXX0O/Epah1hOk7De8WijM40hxVHK/MuFiDGi2TO0JADEW9x1HBMH6s/hAv9LfQE=",
      "rawB64": "KLUv/QBYvQkA5hQ9IkCLqgM44j+lZFsBuQ2EIouzD60CggQHLFqcxZ7fGcMwDAgzADEAMQDb1qFLNT5TkPUv2XooxqIip2Ibw4dBdvgiv5hzyZQEdJwKRoQ+zjs0PdQCzJeUke8e1pTJyM82cMhajc+n4jMHSZMbebW16uwL9mwQH0+e7UrTQlW854q050xBvi6H3qfCILMUPstlZBg3LVRnaG/1L7nYDmD+6uNtDCOnrgaf5eP3L3QGksZYa/g8VHNvnCAlysdtYxWF1KYOm1NhLGpkPdRL697VROBdAjWx8JuYjxGWBS0LWpiCgAbBMAiAZmmMvIn8pnTxbNf6BBcAMulFFRqoa3pLOQIrZsQBh3GYzzI6ppQYJhrw04SMjhqtNDIKMwAnJb/Svaa4rH+Yl6obPIk1qeFWMnaJ6QQ="
    },
    "inbox.json": {
      "text": "{\"type\":\"inbox\",\"subId\":\"s\",\"items\":[{\"id\":\"pending:thr-worker-1:req-7\",\"source\":\"pending_request\",\"from\":{\"threadId\":\"thr-worker-1\"},\"title\":\"Run cargo test?\",\"context\":\"\",\"options\":[],\"recommended\":null,\"expiresAt\":null,\"status\":\"open\",\"answer\":null,\"answeredBy\":null,\"createdAt\":\"2026-11-28T13:00:00Z\",\"updatedAt\":\"2026-11-28T13:00:00Z\",\"humanRequired\":true,\"routedTo\":\"person\",\"pending\":{\"threadId\":\"thr-worker-1\",\"requestId\":\"req-7\",\"questions\":[],\"approval\":{\"kind\":\"command\",\"prompt\":\"cargo test --workspace\"}},\"counted\":true,\"kind\":\"approval\",\"botId\":\"bot-1\",\"dock\":{\"threadId\":\"thr-worker-1\",\"requestId\":\"req-7\"}}]}",
      "len": 624,
      "dictB64": "KLUv/QBYZQAACH0CPGMudA4LFKCA",
      "rawB64": "KLUv/QBYRQoAxlZBIjBt2wZGZpiEFlvoxRczQo3ecMcjKlAns13x3T+YCBoKKhA3ADUAOgANx7fT51Bm0MRv3fECiEM5FYS1wQuBMKPTgS3FtD2v1h2FvGu01/HueWWwPHf8Yxe2ntcW0XcC7aFHhnksr1QxbZpNyscFhbxju7rt8c/3Q5ttOp6gnXZiHRilBHsHzyvTq4/PFVJm9J18sxxHfdx5pbyeQw8Yah5DtXd8QpJkkiSAgjCgQBQFCVAkiud7obSRcoooUMoK4Rg6nmnb591r1K4XTnkFz8LzNNKq4xWkd9nl2OxtOj7PNaHmkMTz3ZrldrxiqGk2Pa/YatzJM+hhuTV0xLN1vAhK+y0HFwDpLCaCDdKiwBEZeNlW4m3NXAvJYUGrERFHBDt0ARNlCEIsvBCVTOjlbBR+NR/FxEBQpCkawgxkW4jbeBKsog=="
    },
    "vcs_diff.json": {
      "text": "{\"diff\":{\"files\":[{\"additions\":3,\"changeType\":\"change\",\"deletions\":1,\"path\":\"src/a.rs\",\"previousPath\":null},{\"additions\":0,\"changeType\":\"rename-pure\",\"deletions\":0,\"path\":\"src/new.rs\",\"previousPath\":\"src/old.rs\"}],\"from\":\"1111111111111111111111111111111111111111\",\"runId\":\"example\",\"scope\":\"turn\",\"state\":\"ready\",\"to\":\"2222222222222222222222222222222222222222\",\"totals\":{\"additions\":3,\"count\":2,\"deletions\":1},\"turn\":1,\"turns\":[{\"capturedAt\":\"2026-11-29T00:00:00Z\",\"runId\":null,\"status\":\"ready\",\"turn\":0},{\"capturedAt\":\"2026-11-29T00:01:00Z\",\"files\":{\"additions\":3,\"count\":2,\"deletions\":1},\"runId\":\"example\",\"status\":\"ready\",\"turn\":1}]},\"reqId\":\"example\",\"threadId\":\"example\",\"type\":\"vcs_diff\"}",
      "len": 694,
      "dictB64": "KLUv/QBYXQYAgwQN/9HvVl6nvVR+m93FYduVebBJc5V10TstA6EsDGVe2vmYHOmamWoeTLJMmbYklf6k8bm4TzX8xeMIXBteJJaaBsbp5YWvSRYgi3zI7b3HlXhkHDScYUntDCuNDoAhh8geJDsopS7+Gvt39r1lTyr8o858Ww/TJgCYfOe/NXhfKKCLupfUvB6ZUY2lByQcBQ/HesPB/jBssnzz4k5yTOpS+HTJhUSb8Q6Ss6nsxi3ArN00lP71dlz3tRw8saOND0IyoSrVnc4FvR4=",
      "rawB64": "KLUv/QBY7QgAVpAxIEBrqgM4i6mt6DZx/JiaV/7SsCndBXEF77IYfzOGYRgQJwApACYAqOH3STzvaphxun7PryHBCe0k6IrYw+ZWXCmdNw72kNlSb+yVWumNTwRN9vXm+4VrdVXMwz4k5ha4lZbv4MVp3EUnY7IVQOkWg/tdD/twAAJmdRpkH5t06IrYQ3Yi8r2L1zekw/09xxPh9a1ldAhez+wtDgN/A/NKrYQAESMd7iQqcF+nYhqjs0DJmGwGW0pCADmMOQKQgnwfBxK3jO+gICBAAkRoUj2AMgAEUvDWXWEKJJGAG4OAIRnOLpQYLAHkzjHuQUzsXbbp3NjSgfeHgc/hE+Rq9gVCxXGnMIJivsIinXYcQlSHdreDK3Zcd5yNIXtl"
    },
    "host_status.json": {
      "text": "{\"type\":\"host_status\",\"subId\":\"status\",\"pressure\":{\"level\":\"elevated\",\"since\":\"2026-11-29T00:00:00Z\",\"reasons\":[{\"signal\":\"cpu\",\"level\":\"elevated\",\"message\":\"CPU busy\"}],\"loadPerCore\":1.5,\"eventLoopDelayMs\":null},\"disk\":{\"level\":\"ok\",\"since\":\"2026-11-29T00:00:00Z\",\"availableBytes\":100,\"totalBytes\":200},\"admission\":{\"running\":2,\"waiting\":3,\"waitingThreadIds\":[\"thread-1\"],\"maxRuns\":null}}",
      "len": 389,
      "dictB64": "KLUv/QBYZQAACH0CPHiw4AILb6GA",
      "rawB64": "KLUv/QBYpQcANhE1I0CLmwP9FhtZq8aNCBRDiGrhO0nBnGlMNAha1egj/FLMUXRNJwAsACwAen601c8rhusw4+sZO8wO6fnFbn7N9SrhiP18R7iwG2C7yPXcPPBQ7NmI/nR0ACwoENczZLt5ko/N43q2DbL6EEPfzfXye55BU1oUMMqyKARMYh7PlBZ9M3wMmDmWrXVW4iS91DNiLDZ9JzzL+KBxDgE2dvg5ELDo+TnEY4VaF1GLCg87eTa+KPAMfauEWn6RhQBc6/Bk9JC2WovvkL651b0map9RSgxb6GAKADNDCcyroO5e7pMmG6d3mtEyLgoF6kon4FRMJw=="
    }
  },
  "multiBlockDict": {
    "len": 159671,
    "b64": "KLUv/QBYxAIA1ANfbXVsdGlwYXQrY29uc3QgbXNnID0gJ+yViOuFle2VmOyEuOyalCBHT0FUIDIg8J+agCAtYmxvY2snO1xuB/x//xxQvepqdHeYKroiisM6RIK8QOTSWVUAABjrIn0BALHvDoQ="
  },
  "multiBlockRaw": {
    "len": 159671,
    "b64": "KLUv/QBY3AMApAZ7InR5cGUiOiJ2Y3NfZGlmZiIsInJlcUlkIjoicl9tdWx0aSIsInRocmVhZHRocGF0Y2giOiIrY29uc3QgbXNnID0gJ+yViOuFle2VmOyEuOyalCBHT0FUIDIg8J+agCAtYmxvY2snO1xuBAB//1xlJF0JqHMxsZ1lVQAAGOsifQEAse8OhA=="
  },
  "rleChecksum": {
    "len": 40044,
    "b64": "KLUv/QRYtQEA1AJ7InR5cGUiOiJwYWdlIiwicmVxSWQiOiJyX3JsZSIsImxpbmVzIjpbIkEiXX0BAOLh6KAMIJKxLw=="
  },
  "page16Dict": {
    "len": 16735,
    "b64": "KLUv/QBYpRAAE48kH3U7c++yQoULQQqlhGKUEMb3oPvrdubeZX36FoL0SQnFKCGM70H31+3Mvcvq6gtBUkIxSgjje9D9dTtz77K29kKQtpRQjBLC+B50f93O3LusvBCkLCUUo4QwvgfdX7cz9+7uLgRJCcUoIYzvQffX7cy9W6Hm7Ggek8KmSXWqbPugLg+WeVzUozO3ka1a3mx2Op2A2/xHh4ijI+HgnX/UDZnjhqiKsklDZZDq+EM1SicF1UHiuIgyaicF1YPs+Ihy1E4KVYPM8YhqVE46qoPEcSHKRN2kUTXIOf6hGrWTQvUgczyiHLWTjuogd1xEPYqThqpBdjxENWonjYpB6rgRFaI26agYpAfwyApY7z68nRA/59I14G18vQA9z9U14318eQE9zoVr4HV8ehF6zqVrgrfFdxfR01xzzXcb315Az3Plmngd316MnnPtGvE+Pl6EnubqmvA2vr2IHubSNcY7OAjK9U06rqMkz52KWbipuI5Sz0FVs7opuB5lz0fVs3JTuBwlnkOVs3TTcB2XHmFeetZlcUMdgIbk1SqldINJ8ZjWpxInuUXywiuvZxcfXXSectGa7xbfXXye5NIa7yI+XXge5ao17yq+uug8JUsXZA6YDmyFhPE/ClmNZkPPB85uQFZpil744LJRBnxjTelc4+Cn8rVo+npt0Mlwyix6wAfS5ap0GEeIy5K9GacX9J1JDA=="
  },
  "zipBomb16MiB": {
    "b64": "KLUv/QBYVAAAEGFhAQD7/znAAgIAEGECABBhAgAQYQIAEGECABBhAgAQYQIAEGECABBhAgAQYQIAEGECABBhAgAQYQIAEGECABBhAgAQYQIAEGECABBhAgAQYQIAEGECABBhAgAQYQIAEGECABBhAgAQYQIAEGECABBhAgAQYQIAEGECABBhAgAQYQIAEGECABBhAgAQYQIAEGECABBhAgAQYQIAEGECABBhAgAQYQIAEGECABBhAgAQYQIAEGECABBhAgAQYQIAEGECABBhAgAQYQIAEGECABBhAgAQYQIAEGECABBhAgAQYQIAEGECABBhAgAQYQIAEGECABBhAgAQYQIAEGECABBhAgAQYUQAAAABAP3/zQsQAgAQYQIAEGECABBhAgAQYQIAEGECABBhAgAQYQIAEGECABBhAgAQYQIAEGECABBhAgAQYQIAEGECABBhAgAQYQIAEGECABBhAgAQYQIAEGECABBhAgAQYQIAEGECABBhAgAQYQIAEGECABBhAgAQYQIAEGECABBhAgAQYQIAEGECABBhAgAQYQIAEGECABBhAgAQYQIAEGECABBhAgAQYQIAEGECABBhAgAQYQIAEGECABBhAgAQYQIAEGECABBhAgAQYQIAEGECABBhAgAQYQIAEGECABBhAgAQYQIAEGECABBhAgAQYQIAEGECABBhAgAQYQIAEGECABBhAQAA"
  },
  "window24": {
    "b64": "KLUv/QBwVAAAEGJiAQD7/znAAgIAEGICABBiAgAQYgIAEGICABBiAgAQYgIAEGICABBiAgAQYgIAEGICABBiAgAQYgIAEGICABBiAgAQYlQAAAABAP3/AwAgJ0ACABBiAgAQYgIAEGICABBiAgAQYgIAEGICABBiAgAQYgIAEGICABBiAgAQYgIAEGICABBiAgAQYgIAEGJUAAAAAQD9/wMAQC6BAgAQYgIAEGICABBiAgAQYgIAEGICABBiAgAQYgIAEGICABBiAgAQYgIAEGICABBiAgAQYgIAEGICABBiVAAAAAEA/f8DAGAugQIAEGICABBiAgAQYgIAEGICABBiAgAQYgIAEGICABBiAgAQYgIAEGICABBiAgAQYgIAEGICABBiAgAQYlwAAAABAP3/AwCAPAEBAgAQYgIAEGICABBiAgAQYgIAEGICABBiAwAQYg=="
  },
  "invalidUtf8": {
    "b64": "KLUv/QBYIQAA//6Aww=="
  },
  "emptyObjDict": {
    "b64": "KLUv/QBYEQAAe30="
  },
  "pingRaw": {
    "b64": "KLUv/QBYeQAAeyJ0eXBlIjoicGluZyJ9"
  }
} as const;

// Hermes has no fatal TextDecoder, so decodeUtf8Strict's own decoder is the one phones run.
describe("client_ws.zstd UTF-8 fallback without TextDecoder", () => {
  it("decodes 1-4 byte sequences across chunk boundaries and rejects malformed UTF-8", async () => {
    vi.stubGlobal("TextDecoder", undefined);
    vi.resetModules();
    try {
      const fresh = await import("./clientWsZstd.ts");
      const identity = (payload: Uint8Array) =>
        fresh.decodeClientWsBinaryFrame(wrapZ1(CLIENT_WS_ZSTD_TAG_IDENTITY, payload.length, payload), "raw");
      // The JSON below as UTF-8 bytes, 1500 times (more than one 8192-unit chunk).
      const ascii = (s: string) => Array.from(s, (c) => c.charCodeAt(0));
      const unit = [...ascii('{"t":"a'), 0xc3, 0xa9, 0xed, 0x95, 0x9c, 0xea, 0xb8, 0x80, 0xf0, 0x9f, 0x90, 0x90, ...ascii('"}')];
      const text = `{"t":"a\u00e9\ud55c\uae00\ud83d\udc10"}`.repeat(1500);
      expect(identity(Uint8Array.from(Array.from({ length: 1500 }, () => unit).flat()))).toEqual({ ok: true, text });
      for (const bad of [[0xc0, 0x80], [0xed, 0xa0, 0x80], [0xf4, 0x90, 0x80, 0x80], [0xe2, 0x82], [0xff]]) {
        expect(identity(Uint8Array.from(bad))).toEqual({ ok: false, reason: "not_utf8" });
      }
    } finally {
      vi.unstubAllGlobals();
      vi.resetModules();
    }
  });
});
