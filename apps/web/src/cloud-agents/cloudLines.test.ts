import { describe, expect, it } from "vitest";
import type { CloudAgentSessionState, CloudAgentTimelineEntry } from "@goat2/contracts-rs";
import { cloudLines, type CloudLineText } from "./cloudLines.ts";

const text: CloudLineText = { steps: (count) => count + " steps", pullRequest: (page) => "Pull request " + page, failed: "It failed" };
const at = (minute: number) => "2026-12-28T10:0" + minute + ":00.000Z";
const session = (lifecycle: string, more: Partial<CloudAgentSessionState> = {}) =>
  ({ id: "s", providerId: "codexCloud", providerInstanceId: "a", lifecycle, createdAt: at(0), updatedAt: at(9), ...more }) as CloudAgentSessionState;
const entry = (id: number, kind: string, more: Partial<CloudAgentTimelineEntry> = {}): CloudAgentTimelineEntry => ({ id, kind, at: at(id), ...more });
const talk = [entry(1, "user_message", { text: "Fix it" }), entry(2, "tool_summary", { count: 3 }), entry(3, "agent_message", { text: "Fixed." })];
/** What a line says, short enough to compare. */
const seen = (...args: Parameters<typeof cloudLines>) => cloudLines(...args).map((line) => {
  const any = line as unknown as { type: string; text?: string; outcome?: string; item?: { type: string; title: string | null; text?: string; message?: string } };
  return [any.type, any.outcome ?? any.text ?? any.item?.text ?? any.item?.message ?? any.item?.title ?? null];
});

describe("a session's conversation as a thread's log", () => {
  it("makes a turn of each message, and ends every turn but the one at work", () => {
    const more = [...talk, entry(4, "user_message", { text: "Add a test" })];
    expect(seen(session("running"), more, text)).toEqual([
      ["input.accepted", "Fix it"], ["run.started", null], ["item.completed", "3 steps"], ["item.completed", "Fixed."], ["run.finished", "completed"],
      ["input.accepted", "Add a test"], ["run.started", null],
    ]);
    expect(seen(session("sleeping"), more, text).at(-1)).toEqual(["run.finished", "completed"]);
  });

  it("numbers the lines in order and keeps the time of each entry", () => {
    const lines = cloudLines(session("sleeping"), talk, text);
    expect(lines.map((line) => line.seq)).toEqual(lines.map((_, index) => index + 1));
    expect(lines.map((line) => line.at)).toEqual([at(1), at(1), at(2), at(3), at(3)]);
  });

  it("shows the last words of a provider that tells no more, once", () => {
    const told = session("sleeping", { message: "All done." });
    expect(seen(told, talk.slice(0, 1), text)).toContainEqual(["item.completed", "All done."]);
    expect(seen(told, undefined, text)).toEqual([["run.started", null], ["item.completed", "All done."], ["run.finished", "completed"]]);
    const repeated = session("sleeping", { message: "Fixed." });
    expect(seen(repeated, talk, text).filter(([, said]) => said === "Fixed.")).toHaveLength(1);
    // The list holds a shortened copy of a long answer.
    expect(seen(session("sleeping", { message: "Fix" }), talk, text).filter(([, said]) => String(said).startsWith("Fix"))).toHaveLength(2);
  });

  it("does not give GOAT's own note to the agent", () => {
    const told = session("sleeping", { message: "The turn was stopped.", messageIsNote: true });
    const last = cloudLines(told, talk, text).at(-2) as unknown as { item: { type: string; message: string; severity: string } };
    expect(last.item).toMatchObject({ type: "system_notice", message: "The turn was stopped.", severity: "info" });
  });

  it("leaves the note about an unknown state to the composer", () => {
    expect(seen(session("not_reported", { message: "It may have arrived.", messageIsNote: true }), talk, text)).toHaveLength(5);
  });

  it("says once where the answers are, when the provider keeps the conversation", () => {
    const elsewhere = { ...text, elsewhere: "Read it there." };
    const told = session("not_reported", { message: "Follow it on its page.", messageIsNote: true });
    expect(seen(told, talk.slice(0, 1), elsewhere)).toEqual([["input.accepted", "Fix it"], ["run.started", null], ["item.completed", "Read it there."], ["run.finished", "completed"]]);
    expect(cloudLines(told, [], elsewhere)).toEqual([]);
  });

  it("says nothing when nothing is known, so the view can explain it", () => {
    expect(cloudLines(session("not_reported"), undefined, text)).toEqual([]);
    expect(cloudLines(session("sleeping"), [], text)).toEqual([]);
  });

  it("shows that a new session is at work before it says anything", () => {
    expect(seen(session("booting"), undefined, text)).toEqual([["run.started", null]]);
  });

  it("ends a failed turn as failed, with its reason once", () => {
    const failed = session("failed", { message: "No quota." });
    const expected = [["item.completed", "No quota."], ["run.finished", "failed"]];
    expect(seen(failed, [...talk.slice(0, 1), entry(2, "error", { text: "No quota." })], text).slice(2)).toEqual(expected);
    expect(seen(session("failed"), [...talk.slice(0, 1), entry(2, "error")], text).slice(2)).toEqual([["item.completed", "It failed"], ["run.finished", "failed"]]);
  });

  it("names only a pull request whose address is a plain page, and skips a kind it does not know", () => {
    const pages = [entry(1, "pull_request", { url: "https://github.com/a/b/pull/4" }), entry(2, "pull_request", { url: "javascript:alert(1)" }), entry(3, "hologram", { text: "?" })];
    expect(seen(session("pr_ready"), pages, text)).toEqual([["run.started", null], ["item.completed", "Pull request https://github.com/a/b/pull/4"], ["run.finished", "completed"]]);
  });
});
