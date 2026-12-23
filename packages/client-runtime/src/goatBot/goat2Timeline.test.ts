import type { LogLine } from "@goat2/contracts-rs";
import { describe, expect, it } from "vite-plus/test";

import {
  applyThreadEvents,
  emptyThreadState,
  projectGoat2Thread,
} from "../goat2/threadProjection.ts";
import { goatBotItemReaders } from "./readers.ts";

// A GOAT 2 host keeps no channel ledger: a person's message in the bot's session thread is the
// projected `input.accepted` line, a user_message with no channel metadata whose messageId is the
// host's input id. That id is also the send receipt's requestKey (ingestGoat2BotMessage).
const AT = "2026-12-05T08:00:00.000Z";
const AT2 = "2026-12-05T08:00:05.000Z";
const THREAD = "bot-session";

const line = <T extends LogLine["type"]>(
  seq: number,
  body: Omit<Extract<LogLine, { type: T }>, "v" | "seq" | "at"> & { readonly at?: string },
): LogLine => ({ ...body, v: 1, seq, at: body.at ?? AT }) as LogLine;

const accepted = (seq: number, inputId: string, clientRequestId: string, text: string) =>
  line<"input.accepted">(seq, {
    type: "input.accepted",
    inputId,
    from: { kind: "user" },
    mode: "followup",
    text,
    clientRequestId,
    at: seq > 3 ? AT2 : AT,
  });

describe("GOAT Bot timeline on a GOAT 2 host", () => {
  it("reads a channel-less person's message by the host input id it carries", () => {
    const state = applyThreadEvents(emptyThreadState(THREAD), THREAD, [accepted(1, "in-7", "k-7", "hi")]);
    const item = projectGoat2Thread(state).visibleTurnItems.map((entry) => entry.item)[0];
    if (item?.type !== "user_message") throw new Error("expected the projected user message");
    expect(item.channel).toBeUndefined();
    expect(item.completedAt).toBeNull();
    expect(goatBotItemReaders.message(item)?.requestKey).toBe("in-7");
    expect(goatBotItemReaders.message(item)?.readAt).toBeNull();
  });

});
