import { expect, it } from "@effect/vitest";
import { ModelSelection } from "@goat/contracts";
import * as Schema from "effect/Schema";
import { Tool } from "effect/ai";

import { advertisedJsonSchema } from "./advertisedJsonSchema.ts";

it("keeps tagged record schemas and optional discriminators as unions", () => {
  const branches = ["read", "write"].map((kind) => ({
    type: "object" as const,
    properties: { kind: { type: "string" as const, enum: [kind] } },
  }));
  const records = branches.map((branch) => ({
    ...branch,
    required: ["kind"],
    additionalProperties: { type: "string" as const },
  }));
  const tool = Tool.dynamic("example", {
    description: "Example",
    parameters: {
      type: "object",
      properties: { optionalTag: { anyOf: branches }, record: { anyOf: records } },
    },
  });
  expect(advertisedJsonSchema(tool).properties).toEqual({
    optionalTag: { anyOf: branches },
    record: { anyOf: records },
  });
});

it("drops enums Gemini rejects: empty, non-string or holding an empty string", () => {
  const tool = Tool.dynamic("example", {
    description: "Example",
    parameters: {
      type: "object",
      properties: {
        level: { type: "integer", enum: [1, 2] },
        blank: { type: "string", enum: ["", "named"] },
        none: { enum: [] },
        mode: { type: "string", enum: ["fast", "slow"] },
        target: {
          anyOf: [
            {
              type: "object",
              properties: { kind: { type: "string", enum: [""] } },
              required: ["kind"],
            },
            {
              type: "object",
              properties: { kind: { type: "string", enum: ["url"] } },
              required: ["kind"],
            },
          ],
        },
      },
    },
  });
  const properties = advertisedJsonSchema(tool).properties as Record<string, unknown>;
  expect(properties.level).toEqual({ type: "integer" });
  expect(properties.blank).toEqual({ type: "string" });
  expect(properties.none).toEqual({});
  expect(properties.mode).toEqual({ type: "string", enum: ["fast", "slow"] });
  expect(JSON.stringify(properties.target)).not.toContain('"enum":[""');
});

it("keeps validation limits, record values and JSON-shaped literal data intact", () => {
  const literal = { type: "integer", maximum: Number.MAX_SAFE_INTEGER, additionalProperties: true };
  const tool = Tool.dynamic("example", {
    description: "Example",
    parameters: {
      type: "object",
      properties: {
        limit: { type: "integer", minimum: 1, maximum: 20 },
        record: { type: "object", additionalProperties: { type: "string" } },
        data: { const: literal, default: literal, examples: [literal] },
        json: { anyOf: [{ type: "string", contentMediaType: "application/json" }] },
        nullableJson: {
          anyOf: [{ type: "null" }, { type: "string", contentMediaType: "application/json" }],
        },
      },
      additionalProperties: false,
      required: ["nullableJson"],
    },
  });
  expect(advertisedJsonSchema(tool)).toMatchObject({
    additionalProperties: false,
    properties: {
      limit: { type: "integer", minimum: 1, maximum: 20 },
      record: { type: "object", additionalProperties: { type: "string" } },
      data: { const: literal, default: literal, examples: [literal] },
      json: { type: "string", contentMediaType: "application/json" },
      nullableJson: {
        anyOf: [{ type: "null" }, { type: "string", contentMediaType: "application/json" }],
      },
    },
  });
});

it("drops JSON noise, merges tagged unions, and keeps the nulls the input accepts", () => {
  const Every = Schema.Struct({ ms: Schema.Int });
  const tool = Tool.make("example", {
    parameters: Schema.Struct({
      threadId: Schema.optional(Schema.NullOr(Schema.String)),
      beforeRunId: Schema.NullOr(Schema.String),
      nothing: Schema.optional(Schema.Null),
      limit: Schema.optional(Schema.Int),
      every: Schema.Union([Every, Schema.fromJsonString(Every)]),
      target: Schema.optional(
        Schema.NullOr(
          Schema.Union([
            Schema.Struct({ kind: Schema.Literal("url"), url: Schema.String }),
            Schema.Struct({ kind: Schema.Literal("number"), number: Schema.Int }),
          ]),
        ),
      ),
    }),
  });

  expect(advertisedJsonSchema(tool)).toEqual({
    type: "object",
    properties: {
      threadId: { anyOf: [{ type: "string" }, { type: "null" }] },
      beforeRunId: { anyOf: [{ type: "string" }, { type: "null" }] },
      nothing: { type: "null" },
      limit: { type: "integer" },
      every: { type: "object", properties: { ms: { type: "integer" } }, required: ["ms"] },
      target: {
        anyOf: [
          {
            type: "object",
            properties: {
              kind: { type: "string", enum: ["url", "number"] },
              url: { type: "string" },
              number: { type: "integer" },
            },
            required: ["kind"],
          },
          { type: "null" },
        ],
      },
    },
    required: ["beforeRunId", "every"],
  });
});

it("keeps a merged tagged union closed only when every branch refuses extra keys", () => {
  const branch = (kind: string, extra: Record<string, unknown>, closed: boolean) => ({
    type: "object",
    properties: { kind: { type: "string", enum: [kind] }, ...extra },
    required: ["kind"],
    ...(closed ? { additionalProperties: false } : {}),
  });
  // The memory scope shape: a closed tagged union nested in a closed tagged union.
  const projectKey = {
    anyOf: [
      branch("repository", { groupingKey: { type: "string" } }, true),
      branch("explicit", { sharedProjectId: { type: "string" } }, true),
    ],
  };
  const tool = Tool.dynamic("example", {
    description: "Example",
    parameters: {
      type: "object",
      properties: {
        scope: {
          anyOf: [branch("user", {}, true), branch("project", { projectKey }, true)],
        },
        nullable: { anyOf: [branch("a", {}, true), branch("b", {}, true), { type: "null" }] },
        mixed: { anyOf: [branch("a", {}, true), branch("b", {}, false)] },
        open: { anyOf: [branch("a", {}, false), branch("b", {}, false)] },
      },
      additionalProperties: false,
    },
  });
  const tag = (...kinds: Array<string>) => ({ type: "string", enum: kinds });

  expect(advertisedJsonSchema(tool).properties).toEqual({
    scope: {
      type: "object",
      properties: {
        kind: tag("user", "project"),
        projectKey: {
          type: "object",
          properties: {
            kind: tag("repository", "explicit"),
            groupingKey: { type: "string" },
            sharedProjectId: { type: "string" },
          },
          required: ["kind"],
          additionalProperties: false,
        },
      },
      required: ["kind"],
      additionalProperties: false,
    },
    nullable: {
      anyOf: [
        {
          type: "object",
          properties: { kind: tag("a", "b") },
          required: ["kind"],
          additionalProperties: false,
        },
        { type: "null" },
      ],
    },
    mixed: { anyOf: [branch("a", {}, true), branch("b", {}, false)] },
    open: { type: "object", properties: { kind: tag("a", "b") }, required: ["kind"] },
  });
});

// regression: Antigravity turned every `T | null` argument of goat_describe into {} for Gemini,
// with no type or description left, so the model could not tell paths from query.
it("advertises an optional key as its type alone, and null only where the input accepts it", () => {
  const tool = Tool.make("example", {
    parameters: Schema.Struct({
      query: Schema.optional(Schema.String.annotate({ description: "Words to search." })),
      paths: Schema.optional(Schema.Array(Schema.String)),
      clearable: Schema.optional(Schema.NullOr(Schema.String)),
      nested: Schema.optional(
        Schema.Struct({
          branch: Schema.optional(Schema.String),
          base: Schema.NullOr(Schema.String),
        }),
      ),
      args: Schema.optional(Schema.Record(Schema.String, Schema.Unknown)),
    }),
  });

  expect(advertisedJsonSchema(tool).properties).toEqual({
    query: { type: "string", description: "Words to search." },
    paths: { type: "array", items: { type: "string" } },
    clearable: { anyOf: [{ type: "string" }, { type: "null" }] },
    nested: {
      type: "object",
      properties: {
        branch: { type: "string" },
        base: { anyOf: [{ type: "string" }, { type: "null" }] },
      },
      required: ["base"],
    },
    args: { type: "object" },
  });
});

// regression: thread.launch advertised modelSelection's instanceId, model and options as {}, the
// Unknown fields its legacy-tolerant decoder reads, so agents guessed the options shape.
it("advertises an input decoded from untyped fields as the shape it decodes to", () => {
  const tool = Tool.make("example", {
    parameters: Schema.Struct({ modelSelection: Schema.optional(ModelSelection) }),
  });
  expect(advertisedJsonSchema(tool).properties).toMatchObject({
    modelSelection: {
      type: "object",
      properties: {
        instanceId: { type: "string" },
        model: { type: "string" },
        options: {
          type: "array",
          items: {
            type: "object",
            properties: {
              id: { type: "string" },
              value: { anyOf: [{ type: "string" }, { type: "boolean" }] },
            },
            required: ["id", "value"],
          },
        },
      },
      required: ["instanceId", "model"],
    },
  });
});
