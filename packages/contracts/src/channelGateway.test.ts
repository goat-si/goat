import { describe, expect, it } from "@effect/vitest";
import * as Schema from "effect/Schema";
import { OrchestrationV2Notification } from "./orchestrationV2Notification.ts";

import {
  BotProfile,
  BotTaskRow,
  BotTaskSummary,
  BotWorkResult,
  ChannelGatewayError,
  ChannelIdentityLinkConsumeInput,
  ChannelNoticeInput,
} from "./index.ts";

const json = <S extends Schema.Codec<unknown, unknown>>(schema: S) => Schema.toCodecJson(schema);

describe("channel gateway wire compatibility and redaction", () => {
  it("decodes task evidence and bot profiles across older and current peers", () => {
    const {
      attemptEvidence: _evidence,
      requiredDeliverables: _required,
      ...oldFields
    } = BotWorkResult.fields;
    const { doneMeans: _doneMeans, ...oldSummary } = BotTaskSummary.fields;
    const oldRow = Schema.Struct({ ...BotTaskRow.fields, task: Schema.Struct(oldSummary) });
    const old = Schema.decodeUnknownSync(
      Schema.Struct({
        ...oldFields,
        task: Schema.Union([
          Schema.Struct({ state: Schema.Literal("known"), row: oldRow }),
          Schema.Struct({ state: Schema.Literal("unavailable"), task: Schema.Struct(oldSummary) }),
        ]),
      }),
    );
    const current = Schema.decodeUnknownSync(BotWorkResult);
    const base = {
      task: {
        state: "known",
        row: {
          kind: "task",
          task: {
            taskId: "task-1",
            title: "Release",
            status: "running",
            updatedAt: "2026-11-04T10:00:00.000Z",
          },
          view: { taskId: "task-1", pinnedAt: null, doneAt: null, readThrough: null },
          lastActivityAt: "2026-11-04T10:00:00.000Z",
          unread: false,
          mainMessagesSinceQuiet: 0,
        },
      },
      codingRows: [],
      remoteWork: [],
      launchesTruncated: false,
      partial: false,
    };
    const newer = {
      ...base,
      attemptEvidence: { summary: "Checks passed", report: "present" },
      requiredDeliverables: [
        { id: "build", criterion: "Build passes", attempt: 1, state: "accepted" },
      ],
      task: {
        ...base.task,
        row: { ...base.task.row, task: { ...base.task.row.task, doneMeans: "Build passes" } },
      },
    };
    expect(current(base)).toEqual(base);
    expect(current(newer).task).toMatchObject({ row: { task: { doneMeans: "Build passes" } } });
    expect(old(newer)).toEqual(base);

    const { color: _color, ...olderProfileFields } = BotProfile.fields;
    const profile = {
      botId: "helper",
      role: "member",
      name: "Helper",
      avatar: null,
      purpose: "",
      defaultModelSelection: null,
      defaultProjectId: null,
      environmentId: "env",
      sessionThreadId: "thread",
      createdAt: "2026-11-11T00:00:00.000Z",
      updatedAt: "2026-11-11T00:00:00.000Z",
      color: "#2F80ED",
    };
    expect(Schema.decodeUnknownExit(Schema.Struct(olderProfileFields))(profile)._tag).toBe(
      "Success",
    );
  });

  it("keeps errors free of echoed channel content, validates fixed notices, and requires identity-link idempotency", () => {
    const error = new ChannelGatewayError({ reason: "idempotency_conflict" });
    expect(Schema.encodeSync(json(ChannelGatewayError))(error)).toEqual({
      _tag: "ChannelGatewayError",
      reason: "idempotency_conflict",
    });
    expect(() =>
      Schema.decodeSync(json(ChannelGatewayError))({
        _tag: "ChannelGatewayError",
        reason: "delivery_failed",
        deliveryErrorCode: "slack_said_no",
      }),
    ).toThrow();

    const replyAddress = {
      kind: "slack",
      connectionId: "slack-1",
      teamId: "T1",
      channelId: "D1",
      rootTs: "1760000000.000300",
    };
    const decodeLink = Schema.decodeUnknownSync(ChannelIdentityLinkConsumeInput);
    const linkBase = { connectionId: "slack-1", externalActorId: "U123", code: "483920" };
    expect(() => decodeLink(linkBase)).toThrow();
    expect(decodeLink({ ...linkBase, idempotencyKey: "T1:Ev9", replyAddress })).toMatchObject({
      replyAddress: { rootTs: "1760000000.000300" },
    });

    const decodeNotice = Schema.decodeUnknownSync(ChannelNoticeInput);
    expect(() =>
      decodeNotice({
        connectionId: "slack-1",
        idempotencyKey: "T1:Ev10",
        replyAddress,
        actor: { externalActorId: "U123" },
        notice: "free_text",
      }),
    ).toThrow();
  });

  it("keeps botProposal notifications forward-compatible across client versions", () => {
    const { botProposal: _proposal, ...olderFields } = OrchestrationV2Notification.fields;
    const decodeOlder = Schema.decodeUnknownSync(Schema.Struct(olderFields));
    const decode = Schema.decodeUnknownSync(OrchestrationV2Notification);
    const notification = {
      source: { kind: "goat_bot_event" },
      outcome: "updated",
      summary: "Bot proposal: Reviewer",
    };
    const botProposal = {
      proposalId: "a".repeat(64),
      expiresAt: "2026-10-19T00:00:00.000Z",
      fields: {
        name: "Reviewer",
        avatar: null,
        purpose: "Review changes",
        instructions: "Read tests",
        why: "Reduce churn",
      },
      status: "pending",
    };
    expect(decodeOlder({ ...notification, botProposal })).toEqual(notification);
    expect(
      decode({ ...notification, botProposal: { ...botProposal, status: "future" } }),
    ).not.toHaveProperty("botProposal");
  });
});
