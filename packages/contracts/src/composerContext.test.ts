import { describe, expect, it } from "vite-plus/test";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";

import {
  COMPOSER_CONTEXT_KINDS,
  ComposerContextKind,
  ComposerContextRecord,
  KnownComposerContextRecord,
  OrchestrationMessageContext,
  ResponseContextRecord,
  UnknownContextRecord,
} from "./composerContext.ts";
import { ForwardCompatibleArray } from "./baseSchemas.ts";

const decodeRecord = Schema.decodeUnknownOption(ComposerContextRecord);
const decodeContext = Schema.decodeUnknownSync(OrchestrationMessageContext);
const encodeContext = Schema.encodeUnknownSync(Schema.toCodecJson(OrchestrationMessageContext));

const base = { version: 1, contextId: "ctx_1" } as const;
const skillRecord = { ...base, kind: "skill", label: "$pinchtab", name: "pinchtab" } as const;
const terminalRecord = {
  ...base,
  kind: "terminal",
  label: "Terminal 1",
  terminalId: "term-1",
  terminalLabel: "Terminal 1",
  lineStart: 1,
  lineEnd: 2,
  text: "error: boom",
} as const;
const threadRecord = {
  ...base,
  kind: "thread",
  label: "Fix login flow",
  environmentId: "environment-1",
  threadId: "thread-1",
  title: "Fix login flow",
} as const;
const previewAnnotation = {
  ...base,
  kind: "preview-annotation",
  label: "Checkout",
  annotationId: "ann_1",
  pageUrl: "http://localhost:3000/checkout",
  pageTitle: "Checkout",
  comment: "Make this bigger",
  targetSummary: "1 selected element",
  styleChanges: ["font-size: 20px"],
  elements: [],
  screenshotContextId: "ctx_2",
};
const responseRecord = {
  ...base,
  kind: "response",
  label: "Reviewer finished",
  citation: {
    version: 1,
    environmentId: "environment-1",
    threadId: "thread-1",
    messageId: "message-1",
    text: "Reviewer finished and returned blocked on one finding.",
    start: 0,
    end: 54,
    prefix: "",
    suffix: "",
  },
  itemId: "turn-item-1",
  subagents: [{ threadId: "thread-2", title: "child" }],
};

describe("ComposerContextRecord bounds, whitespace, and wire compatibility", () => {
  it("bounds unknown payloads, blocks malformed known kinds, and preserves whitespace in paths", () => {
    expect(Option.isNone(decodeRecord({ ...base, kind: "image", label: "x" }))).toBe(true);
    expect(Option.isNone(decodeRecord({ ...responseRecord, itemId: undefined, payload: {} }))).toBe(
      true,
    );
    const unknown = { ...base, kind: "future-thing", label: "Future" };
    expect(Option.isSome(decodeRecord({ ...unknown, payload: "x".repeat(63_998) }))).toBe(true);
    expect(Option.isNone(decodeRecord({ ...unknown, payload: "x".repeat(63_999) }))).toBe(true);
    expect(Option.isNone(decodeRecord({ ...unknown, payload: '"'.repeat(32_000) }))).toBe(true);

    const mention = { ...base, kind: "mention", label: "@trailing.txt ", path: "trailing.txt " };
    const decoded = decodeContext({ version: 1, records: [mention] });
    expect(decodeContext(encodeContext(decoded)).records).toEqual([mention]);
    expect(Option.isNone(decodeRecord({ ...mention, path: "" }))).toBe(true);
  });

  it("rejects aggregate context overflow, >200 records, and duplicate normalized contextIds", () => {
    const record = {
      ...previewAnnotation,
      styleChangeDetails: Array.from({ length: 200 }, () => ({
        targetId: "target",
        selector: null,
        property: "content",
        previousValue: "x".repeat(8_000),
        value: "y".repeat(8_000),
      })),
    };
    expect(() =>
      decodeContext({
        version: 1,
        records: Array.from({ length: 6 }, (_, index) => ({ ...record, contextId: `ctx_${index}` })),
      }),
    ).toThrow();
    expect(() =>
      decodeContext({ version: 1, records: Array.from({ length: 201 }, () => ({})) }),
    ).toThrow();
    expect(() =>
      decodeContext({
        version: 1,
        records: [skillRecord, { ...terminalRecord, contextId: " ctx_1 " }],
      }),
    ).toThrow();
  });

  it("drops unencodable wire records and lets pre-response readers drop response while keeping siblings", () => {
    const wire = encodeContext({
      version: 1,
      records: [
        decodeContext({ version: 1, records: [terminalRecord] }).records[0],
        { ...base, contextId: "ctx_2", kind: "future-kind", label: "x", payload: { count: Number.NaN } },
        { ...base, contextId: "ctx_4", kind: "future-kind", label: "y", payload: { n: 1n } },
      ],
    });
    expect(decodeContext(wire).records.map((record) => record.contextId)).toEqual(["ctx_1"]);

    const olderKinds = COMPOSER_CONTEXT_KINDS.filter((kind) => kind !== "response");
    const OlderRecord = Schema.Union([
      ...KnownComposerContextRecord.members.filter((member) => member !== ResponseContextRecord),
      Schema.Struct({
        ...UnknownContextRecord.fields,
        kind: ComposerContextKind.check(
          Schema.isPattern(new RegExp(`^(?!(?:${olderKinds.join("|")})$)`)),
        ),
      }),
    ]);
    const decodeOlder = Schema.decodeUnknownSync(
      Schema.Struct({
        version: Schema.Literal(1),
        records: Schema.Array(Schema.Unknown).pipe(
          Schema.decodeTo(ForwardCompatibleArray(OlderRecord)),
        ),
      }),
    );
    const reply = { ...responseRecord, contextId: "ctx_reply" };
    const thread = { ...threadRecord, contextId: "ctx_thread" };
    const responseWire = encodeContext(decodeContext({ version: 1, records: [reply, thread] }));
    expect(decodeOlder(responseWire).records).toEqual([thread]);
  });
});
