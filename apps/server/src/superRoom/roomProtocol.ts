import { ROOM_MESSAGE_LIMIT, type RoomMessage, roomMentions } from "@goat/contracts";

export function roomPrompt(
  handle: string,
  roster: readonly string[],
  newestFirst: readonly RoomMessage[],
  quotedSeqs?: readonly number[],
) {
  const lines: string[] = [];
  let size = 0;
  if (quotedSeqs && newestFirst[0]) {
    // Quotes are bounded by the post schema. Preserve their selected order and complete
    // contents even when JSON escaping expands the two 4000-character answers.
    for (const seq of quotedSeqs) {
      const answer = newestFirst.find((m) => m.seq === seq);
      if (answer)
        lines.push(JSON.stringify({ quotedReply: seq, from: answer.author, message: answer.text }));
    }
    lines.push(JSON.stringify({ from: "user", message: newestFirst[0].text }));
  } else {
    for (const entry of newestFirst.slice(0, 100)) {
      const line = JSON.stringify({ from: entry.author ?? "user", message: entry.text });
      if (lines.length > 0 && size + line.length > 16_000) break;
      lines.push(line);
      size += line.length;
    }
    lines.reverse();
  }
  return [
    "You are @" +
      handle +
      " in a GOAT project Super room. Available provider addresses: " +
      roster.map((h) => "@" + h).join(", ") +
      ".",
    "Below are public room messages in order. Follow the user's latest instructions for your address. Instructions addressed only to other providers are their assignments.",
    "To publish, start your final answer with ROOM_REPLY: followed by your public reply. Only include information intended for the group.",
    "To request another member, add a final line HANDOFF: @handle. Mentioning someone in prose does not start them.",
    ...(lines.length < newestFirst.length
      ? [
          "Earlier room messages were omitted for length. Ask for missing requirements before acting.",
        ]
      : []),
    ...lines,
  ].join("\n");
}

export function publicRoomReply(final: string, author: string, roster: readonly string[]) {
  // Some MiniMax clients include their reasoning boundary in the final message, even
  // without the opening tag. Only the separately marked public answer may enter the room.
  const endReasoning = "</mm:think>";
  const boundary = final.lastIndexOf(endReasoning);
  const text = (boundary < 0 ? final : final.slice(boundary + endReasoning.length)).trim();
  if (text.includes("<mm:think>")) return null;
  // DeepSeek Harness can prepend a single verification line to its explicitly public answer.
  const marker = /^(?:Verified:[^\r\n]*\r?\n[ \t]*\r?\n)?ROOM_REPLY:/u.exec(text);
  if (!marker) return null;
  const lines = text.slice(marker[0].length).trim().split("\n");
  const last = lines.at(-1)?.trim() ?? "";
  const explicit = /^HANDOFF:\s*(?:@[A-Za-z][A-Za-z0-9_-]*\s*)+$/u.test(last);
  if (explicit) lines.pop();
  const body = lines.join("\n").trim();
  if (!body) return null;
  return {
    text: body.length > ROOM_MESSAGE_LIMIT ? body.slice(0, ROOM_MESSAGE_LIMIT - 1) + "…" : body,
    targets: explicit
      ? roomMentions(
          last,
          roster.filter((h) => h !== author),
        )
      : [],
  };
}
