import assert from "node:assert/strict";
import { describe, test } from "node:test";

import {
  chunkAndFormatSlackMessage,
  chunkSlackMessage,
  DEFAULT_MAX_ATTACHMENT_BYTES,
  filterSlackAttachments,
  formatSlackMrkdwn,
  isAllowedSlackDownloadUrl,
  MAX_SLACK_REPLY_CHUNKS,
  routeSlackEvent,
  sanitizeSlackFilename,
  stripBotMention,
  validateSlackAttachment,
  type SlackFileObject,
  type SlackRoutingConfig,
} from "../src/slack/index.ts";

describe("Slack attachment guard & filename sanitization", () => {
  const validFile = (overrides: Partial<SlackFileObject> = {}): SlackFileObject => ({
    id: "F01VALID",
    name: "screenshot.png",
    mimetype: "image/png",
    size: 4096,
    url_private_download: "https://files.slack.com/files-pri/T01-F01/download/screenshot.png",
    ...overrides,
  });

  test("accepts valid PNG, PDF, plain text, and safe source fallback files", () => {
    const files: SlackFileObject[] = [
      validFile(),
      validFile({ id: "F02PDF", name: "spec.pdf", mimetype: "application/pdf", size: 10240 }),
      validFile({ id: "F03TXT", name: "notes.txt", mimetype: "text/plain; charset=utf-8", size: 512 }),
      validFile({
        id: "F04RS",
        name: "bridge.rs",
        mimetype: "application/octet-stream",
        size: 2048,
        url_private_download: "https://cdn.slack-files.com/T01/bridge.rs",
      }),
    ];
    const result = filterSlackAttachments(files);
    assert.equal(result.accepted.length, 4);
    assert.equal(result.rejected.length, 0);
    assert.equal(result.totalAcceptedBytes, 4096 + 10240 + 512 + 2048);
    assert.equal(result.accepted[3]?.mimeType, "text/plain");
  });

  test("rejects oversized files, excess counts, and batch total size overflow", () => {
    const tooBig = validateSlackAttachment(
      validFile({ id: "F_BIG", size: DEFAULT_MAX_ATTACHMENT_BYTES + 1 }),
    );
    assert.equal(tooBig.ok, false);
    if (!tooBig.ok) assert.equal(tooBig.rejected.reason, "size_exceeded");

    const manyFiles = Array.from({ length: 12 }, (_, index) =>
      validFile({ id: `F_${index}`, name: `img-${index}.png`, size: 100 }),
    );
    const countRes = filterSlackAttachments(manyFiles);
    assert.equal(countRes.accepted.length, 10);
    assert.equal(countRes.rejected.length, 2);
    assert.equal(countRes.rejected[0]?.reason, "count_exceeded");

    const largeBatch = [
      validFile({ id: "F_B1", size: 20 * 1024 * 1024 }),
      validFile({ id: "F_B2", size: 20 * 1024 * 1024 }),
      validFile({ id: "F_B3", size: 15 * 1024 * 1024 }),
    ];
    const totalRes = filterSlackAttachments(largeBatch);
    assert.equal(totalRes.accepted.length, 2);
    assert.equal(totalRes.rejected.length, 1);
    assert.equal(totalRes.rejected[0]?.reason, "total_size_exceeded");
  });

  test("blocks dangerous MIME types and executable/scriptable extensions", () => {
    const blockedCases: SlackFileObject[] = [
      validFile({ id: "F1", name: "installer.exe", mimetype: "application/x-msdownload" }),
      validFile({ id: "F2", name: "app.dmg", mimetype: "application/octet-stream" }),
      validFile({ id: "F3", name: "setup.pkg", mimetype: "text/plain" }),
      validFile({ id: "F4", name: "run.sh", mimetype: "text/plain" }),
      validFile({ id: "F5", name: "page.html", mimetype: "text/html" }),
      validFile({ id: "F6", name: "vector.svg", mimetype: "image/svg+xml" }),
      validFile({ id: "F7", name: "patch.msi", mimetype: "application/x-msi" }),
    ];
    for (const file of blockedCases) {
      const res = validateSlackAttachment(file);
      assert.equal(res.ok, false, `expected ${file.name} to be blocked`);
      if (!res.ok) assert.equal(res.rejected.reason, "blocked_type");
    }
  });

  test("enforces strict HTTPS Slack host allowlist against SSRF URLs", () => {
    assert.equal(isAllowedSlackDownloadUrl("https://files.slack.com/files-pri/T1/a.png"), true);
    assert.equal(isAllowedSlackDownloadUrl("https://files-origin.slack.com/a.png"), true);
    assert.equal(isAllowedSlackDownloadUrl("https://edge.slack-files.com/a.png"), true);

    assert.equal(isAllowedSlackDownloadUrl("http://files.slack.com/a.png"), false);
    assert.equal(isAllowedSlackDownloadUrl("https://evil.example.com/a.png"), false);
    assert.equal(isAllowedSlackDownloadUrl("https://files.slack.com.evil.com/a.png"), false);
    assert.equal(isAllowedSlackDownloadUrl("https://user:pass@files.slack.com/a.png"), false);
    assert.equal(isAllowedSlackDownloadUrl("https://169.254.169.254/latest/meta-data"), false);
    assert.equal(isAllowedSlackDownloadUrl("https://files.slack.com:8443/a.png"), false);

    const ssrfRes = validateSlackAttachment(
      validFile({ url_private_download: "https://evil.example.com/steal-token.png" }),
    );
    assert.equal(ssrfRes.ok, false);
    if (!ssrfRes.ok) assert.equal(ssrfRes.rejected.reason, "disallowed_url");
  });

  test("sanitizes path traversal, control chars, bidi controls, trailing dots, and long filenames", () => {
    assert.equal(sanitizeSlackFilename("../../etc/passwd"), "passwd");
    assert.equal(sanitizeSlackFilename("dir\\..\\..\\secret.txt"), "secret.txt");
    assert.equal(sanitizeSlackFilename("bad\u0000\u001fname.png"), "badname.png");
    assert.equal(sanitizeSlackFilename("..."), "attachment");
    assert.equal(sanitizeSlackFilename("../../../", "F99"), "attachment-F99");
    assert.equal(sanitizeSlackFilename("report.txt..."), "report.txt");
    assert.equal(sanitizeSlackFilename("notes.md. "), "notes.md");
    assert.equal(
      sanitizeSlackFilename("a\u202Egpj\u202A\u202B\u202C\u202D\u2066\u2067\u2068\u2069\u200E\u200F\u061C.txt"),
      "agpj.txt",
    );

    // Trailing dots and RTLO bidi spoofing cannot bypass blocked extension detection
    const trailingDotsExe = validateSlackAttachment(
      validFile({ id: "F_DOT_EXE", name: "payload.exe..", mimetype: "text/plain" }),
    );
    assert.equal(trailingDotsExe.ok, false);
    if (!trailingDotsExe.ok) {
      assert.equal(trailingDotsExe.rejected.filename, "payload.exe");
      assert.equal(trailingDotsExe.rejected.reason, "blocked_type");
    }

    const rtloExe = validateSlackAttachment(
      validFile({ id: "F_RTLO", name: "invoice\u202Egpj.exe", mimetype: "text/plain" }),
    );
    assert.equal(rtloExe.ok, false);
    if (!rtloExe.ok) {
      assert.equal(rtloExe.rejected.filename, "invoicegpj.exe");
      assert.equal(rtloExe.rejected.reason, "blocked_type");
    }

    const longName = `${"a".repeat(240)}.json`;
    const sanitizedLong = sanitizeSlackFilename(longName);
    assert.equal(sanitizedLong.length <= 180, true);
    assert.equal(sanitizedLong.endsWith(".json"), true);
  });
});

describe("Slack event routing & message chunking", () => {
  const baseConfig = {
    teamId: "T01TEAM",
    botUserId: "U01BOT",
    trackedThreadKeys: new Set(["C01CHAN:1700000000.000100"]),
  };

  const makeCallback = (event: Record<string, unknown>, overrides: Record<string, unknown> = {}) => ({
    type: "event_callback",
    team_id: "T01TEAM",
    event_id: "Ev01ABCDE",
    event_time: 1700000001,
    event,
    ...overrides,
  });

  test("routes DMs, strips app_mention bot tags, and preserves threadTs for tracked replies", () => {
    const dm = routeSlackEvent(
      makeCallback({
        type: "message",
        channel: "D01DM",
        channel_type: "im",
        user: "U02USER",
        text: "hello from dm",
        ts: "1700000001.000100",
        client_msg_id: "cmsg-dm-1",
      }),
      baseConfig,
    );
    assert.equal(dm.kind, "route");
    if (dm.kind === "route") {
      assert.equal(dm.routed.surface, "dm");
      assert.equal(dm.routed.isDirectMessage, true);
      assert.equal(dm.routed.messageKey, "T01TEAM:D01DM:1700000001.000100");
      assert.equal(dm.routed.text, "hello from dm");
      assert.equal(dm.routed.replyAddress.channelId, "D01DM");
      assert.equal(dm.routed.replyAddress.threadTs, undefined);
      assert.equal(dm.routed.dedup.clientMsgId, "cmsg-dm-1");
      assert.equal(dm.routed.dedup.messageKey, "T01TEAM:D01DM:1700000001.000100");
      assert.equal(dm.routed.dedup.dedupeKey, "T01TEAM:Ev01ABCDE");
    }

    const mention = routeSlackEvent(
      makeCallback({
        type: "app_mention",
        channel: "C01CHAN",
        channel_type: "channel",
        user: "U02USER",
        text: "  <@U01BOT>   deploy <@U01BOT|goat> now  ",
        ts: "1700000002.000200",
      }),
      baseConfig,
    );
    assert.equal(mention.kind, "route");
    if (mention.kind === "route") {
      assert.equal(mention.routed.surface, "mention");
      assert.equal(mention.routed.isDirectMessage, false);
      assert.equal(mention.routed.messageKey, "T01TEAM:C01CHAN:1700000002.000200");
      assert.equal(mention.routed.text, "deploy now");
      assert.equal(mention.routed.replyAddress.threadTs, "1700000002.000200");
    }

    const trackedReply = routeSlackEvent(
      makeCallback({
        type: "message",
        channel: "C01CHAN",
        channel_type: "channel",
        user: "U02USER",
        text: "follow up without mention",
        ts: "1700000005.000500",
        thread_ts: "1700000000.000100",
      }),
      baseConfig,
    );
    assert.equal(trackedReply.kind, "route");
    if (trackedReply.kind === "route") {
      assert.equal(trackedReply.routed.surface, "thread");
      assert.equal(trackedReply.routed.isDirectMessage, false);
      assert.equal(trackedReply.routed.messageKey, "T01TEAM:C01CHAN:1700000005.000500");
      assert.equal(trackedReply.routed.replyAddress.threadTs, "1700000000.000100");
      assert.equal(trackedReply.routed.dedup.conversationKey, "T01TEAM:C01CHAN:1700000000.000100");
    }
  });

  test("allows file_share subtype and ignores bot self-messages and noisy subtypes", () => {
    const fileShare = routeSlackEvent(
      makeCallback({
        type: "message",
        subtype: "file_share",
        channel: "D01DM",
        channel_type: "im",
        user: "U02USER",
        text: "",
        ts: "1700000009.000900",
        files: [
          {
            id: "F01",
            name: "trace.log",
            mimetype: "text/plain",
            size: 320,
            url_private_download: "https://files.slack.com/files-pri/T01TEAM-F01/trace.log",
          },
        ],
      }),
      baseConfig,
    );
    assert.equal(fileShare.kind, "route");
    if (fileShare.kind === "route") {
      assert.equal(fileShare.routed.attachments.length, 1);
      assert.equal(fileShare.routed.attachments[0]?.filename, "trace.log");
    }

    const ownBot = routeSlackEvent(
      makeCallback({
        type: "message",
        channel: "D01DM",
        channel_type: "im",
        user: "U01BOT",
        text: "loop",
        ts: "1700000010.000100",
      }),
      baseConfig,
    );
    assert.deepEqual(ownBot, { kind: "ignore", reason: "own_bot" });

    const botIdMsg = routeSlackEvent(
      makeCallback({
        type: "message",
        channel: "D01DM",
        channel_type: "im",
        user: "U02USER",
        bot_id: "B01OTHER",
        text: "other bot",
        ts: "1700000011.000100",
      }),
      baseConfig,
    );
    assert.deepEqual(botIdMsg, { kind: "ignore", reason: "bot_message" });

    const changed = routeSlackEvent(
      makeCallback({
        type: "message",
        subtype: "message_changed",
        channel: "D01DM",
        channel_type: "im",
        user: "U02USER",
        text: "edited",
        ts: "1700000012.000100",
      }),
      baseConfig,
    );
    assert.deepEqual(changed, { kind: "ignore", reason: "ignored_subtype" });

    const untrackedChannel = routeSlackEvent(
      makeCallback({
        type: "message",
        channel: "C01CHAN",
        channel_type: "channel",
        user: "U02USER",
        text: "ambient chatter",
        ts: "1700000013.000100",
      }),
      baseConfig,
    );
    assert.deepEqual(untrackedChannel, { kind: "ignore", reason: "untracked_channel_message" });

    assert.equal(stripBotMention("<@U01BOT> ping <@U02OTHER>", "U01BOT"), "ping <@U02OTHER>");
  });

  test("requires mention in mpim, supports rich_text fallback, enforces allowlists, team_id, revocations, and mrkdwn", () => {
    // Unmentioned mpim (group DM) message is ignored; only `channel_type === "im"` is an unmentioned DM.
    const unmentionedMpim = routeSlackEvent(
      makeCallback({
        type: "message",
        channel: "G01MPIM",
        channel_type: "mpim",
        user: "U02USER",
        text: "group chatter without mention",
        ts: "1700000020.000100",
      }),
      baseConfig,
    );
    assert.deepEqual(unmentionedMpim, { kind: "ignore", reason: "untracked_channel_message" });

    // Mentioning bot via app_mention in mpim routes as mention with isDirectMessage=false and rich_text fallback.
    const mentionedMpim = routeSlackEvent(
      makeCallback({
        type: "app_mention",
        channel: "G01MPIM",
        channel_type: "mpim",
        user: "U02USER",
        text: "",
        blocks: [
          {
            type: "rich_text",
            elements: [
              {
                type: "rich_text_section",
                elements: [
                  { type: "user", user_id: "U01BOT" },
                  { type: "text", text: " from rich text" },
                ],
              },
            ],
          },
        ],
        ts: "1700000020.000200",
      }),
      baseConfig,
    );
    assert.equal(mentionedMpim.kind, "route");
    if (mentionedMpim.kind === "route") {
      assert.equal(mentionedMpim.routed.surface, "mention");
      assert.equal(mentionedMpim.routed.isDirectMessage, false);
      assert.equal(mentionedMpim.routed.text, "from rich text");
    }

    const deniedChan = routeSlackEvent(
      makeCallback({
        type: "app_mention",
        channel: "C99OTHER",
        user: "U02USER",
        text: "<@U01BOT> hi",
        ts: "1700000021.000100",
      }),
      { ...baseConfig, channelScope: "listed", allowedChannelIds: new Set(["C01CHAN"]) },
    );
    assert.deepEqual(deniedChan, { kind: "ignore", reason: "channel_not_allowed" });

    const externalUser = routeSlackEvent(
      makeCallback({
        type: "message",
        channel: "D01DM",
        channel_type: "im",
        user: "U99EXT",
        user_team: "T99OTHER",
        text: "external",
        ts: "1700000022.000100",
      }),
      baseConfig,
    );
    assert.deepEqual(externalUser, { kind: "ignore", reason: "external_user" });

    const teamMismatch = routeSlackEvent(
      makeCallback(
        {
          type: "message",
          channel: "D01DM",
          channel_type: "im",
          user: "U02USER",
          text: "wrong team",
          ts: "1700000023.000100",
        },
        { team_id: "T99OTHER" },
      ),
      baseConfig,
    );
    assert.deepEqual(teamMismatch, { kind: "ignore", reason: "team_mismatch" });

    const missingTeamOnEvent = routeSlackEvent(
      makeCallback(
        {
          type: "message",
          channel: "D01DM",
          channel_type: "im",
          user: "U02USER",
          text: "no team_id",
          ts: "1700000023.000200",
        },
        { team_id: undefined },
      ),
      baseConfig,
    );
    assert.deepEqual(missingTeamOnEvent, { kind: "ignore", reason: "missing_team_id" });

    const unsetExpectedTeamConfig: SlackRoutingConfig = { ...baseConfig, teamId: "" };
    const missingExpectedTeam = routeSlackEvent(
      makeCallback({
        type: "message",
        channel: "D01DM",
        channel_type: "im",
        user: "U02USER",
        text: "no expected team",
        ts: "1700000023.000300",
      }),
      unsetExpectedTeamConfig,
    );
    assert.deepEqual(missingExpectedTeam, { kind: "ignore", reason: "missing_expected_team" });

    const revoked = routeSlackEvent(
      makeCallback({
        type: "tokens_revoked",
        tokens: { bot: ["U01BOT"] },
      }),
      baseConfig,
    );
    assert.equal(revoked.kind, "revocation");
    if (revoked.kind === "revocation") {
      assert.equal(revoked.revocation.kind, "tokens_revoked");
    }

    const uninstalled = routeSlackEvent(makeCallback({ type: "app_uninstalled" }), baseConfig);
    assert.equal(uninstalled.kind, "revocation");
    if (uninstalled.kind === "revocation") {
      assert.equal(uninstalled.revocation.kind, "app_uninstalled");
    }

    assert.equal(
      formatSlackMrkdwn("# Heading\n**bold** [docs](https://example.com) <!channel>"),
      "*Heading*\n*bold* <https://example.com|docs> &lt;!channel&gt;",
    );
  });

  test("eliminates non-DM channel mention double-ingest across message + app_mention", () => {
    // Exact review probe: same Slack message arrives as both `message` (with <@U01BOT>)
    // and `app_mention` with distinct event_ids and no client_msg_id on app_mention.
    const rawMessageCopy = routeSlackEvent(
      makeCallback(
        {
          type: "message",
          channel: "C01CHAN",
          channel_type: "channel",
          user: "U02USER",
          text: "<@U01BOT> ship release",
          ts: "1700000050.000100",
          client_msg_id: "cmsg-only-on-message",
        },
        { event_id: "Ev01RAWMSG" },
      ),
      baseConfig,
    );
    assert.deepEqual(rawMessageCopy, { kind: "ignore", reason: "handled_by_app_mention" });

    // Threaded mention in tracked thread also ignores raw `message` so `app_mention` handles it once.
    const rawThreadedMention = routeSlackEvent(
      makeCallback(
        {
          type: "message",
          channel: "C01CHAN",
          channel_type: "channel",
          user: "U02USER",
          text: "<@U01BOT> update thread",
          ts: "1700000050.000200",
          thread_ts: "1700000000.000100",
        },
        { event_id: "Ev01RAWTHREAD" },
      ),
      baseConfig,
    );
    assert.deepEqual(rawThreadedMention, { kind: "ignore", reason: "handled_by_app_mention" });

    const appMentionCopy = routeSlackEvent(
      makeCallback(
        {
          type: "app_mention",
          channel: "C01CHAN",
          channel_type: "channel",
          user: "U02USER",
          text: "<@U01BOT> ship release",
          ts: "1700000050.000100",
        },
        { event_id: "Ev02APPMENTION" },
      ),
      baseConfig,
    );
    assert.equal(appMentionCopy.kind, "route");
    if (appMentionCopy.kind === "route") {
      assert.equal(appMentionCopy.routed.surface, "mention");
      assert.equal(appMentionCopy.routed.isDirectMessage, false);
      assert.equal(appMentionCopy.routed.messageKey, "T01TEAM:C01CHAN:1700000050.000100");
      assert.equal(appMentionCopy.routed.text, "ship release");
    }
  });

  test("chunks raw text before escaping so entities and links never split, and caps at 10 chunks", () => {
    // 1. Heavy <&> expansion must re-split raw slices cleanly without ever breaking &amp;/&lt;/&gt;.
    const heavyEscapes = Array.from({ length: 40 }, () => "a<b&c>d").join(" ");
    const escapeChunks = chunkAndFormatSlackMessage(heavyEscapes, { maxChars: 60 });
    assert.ok(escapeChunks.length >= 4);
    for (const chunk of escapeChunks) {
      assert.ok(chunk.length <= 60, `chunk exceeded 60: ${chunk.length}`);
      // Verify no broken HTML entity fragments at boundaries or inside.
      const withoutValidEntities = chunk.replace(/&(?:amp|lt|gt);/g, "");
      assert.equal(withoutValidEntities.includes("&"), false, `broken entity in chunk: ${chunk}`);
      assert.equal(withoutValidEntities.includes("<"), false, `unescaped < in chunk: ${chunk}`);
      assert.equal(withoutValidEntities.includes(">"), false, `unescaped > in chunk: ${chunk}`);
    }

    // 2. Markdown links near chunk boundaries never split `<https://...|label>`.
    const linkText = Array.from(
      { length: 8 },
      (_, i) => `See [release notes ${i}](https://example.com/r/${i}?a=1&b=2) for details.`,
    ).join(" ");
    const linkChunks = chunkAndFormatSlackMessage(linkText, { maxChars: 110 });
    assert.ok(linkChunks.length >= 3);
    for (const chunk of linkChunks) {
      assert.ok(chunk.length <= 110, `link chunk exceeded 110: ${chunk.length}`);
      const opens = chunk.match(/</g)?.length ?? 0;
      const closes = chunk.match(/>/g)?.length ?? 0;
      assert.equal(opens, closes, `broken mrkdwn link in chunk: ${chunk}`);
      const withoutLinks = chunk.replace(/<https:\/\/[^<>|]+\|[^<>]+>/g, "");
      assert.equal(withoutLinks.includes("<"), false, `partial link open in chunk: ${chunk}`);
      assert.equal(withoutLinks.includes(">"), false, `partial link close in chunk: ${chunk}`);
    }

    // 3. Fenced code block with heavy escaping stays <= maxChars and preserves balanced fences.
    const escapedCode = `\`\`\`ts\n${Array.from({ length: 20 }, (_, i) => `if (a_${i} < b && c > d) {}`).join("\n")}\n\`\`\``;
    const escapedCodeChunks = chunkAndFormatSlackMessage(escapedCode, { maxChars: 120 });
    assert.ok(escapedCodeChunks.length >= 3);
    for (const chunk of escapedCodeChunks) {
      assert.ok(chunk.length <= 120, `code chunk exceeded 120: ${chunk.length}`);
      const fenceCount = chunk.match(/^```/gm)?.length ?? 0;
      assert.equal(fenceCount % 2, 0, `unbalanced code fence:\n${chunk}`);
    }

    // 4. Replies exceeding MAX_SLACK_REPLY_CHUNKS (10) cap cleanly at 10 with truncation suffix <= maxChars.
    assert.equal(MAX_SLACK_REPLY_CHUNKS, 10);
    const hugeReply = Array.from({ length: 200 }, (_, i) => `Line ${i}: payload & <status>`).join("\n");
    const capped = chunkAndFormatSlackMessage(hugeReply, { maxChars: 120 });
    assert.equal(capped.length, MAX_SLACK_REPLY_CHUNKS);
    for (const chunk of capped) {
      assert.ok(chunk.length <= 120, `capped chunk exceeded 120: ${chunk.length}`);
    }
    assert.equal(capped[9]?.includes("truncated"), true);
  });

  test("chunks long replies >3900 chars cleanly and preserves fenced code blocks", () => {
    const prose = Array.from({ length: 120 }, (_, i) => `Paragraph ${i}: ${"word ".repeat(12)}`).join(
      "\n\n",
    );
    const proseChunks = chunkSlackMessage(prose, 3900);
    assert.ok(proseChunks.length >= 2);
    for (const chunk of proseChunks) {
      assert.ok(chunk.length <= 3900, `chunk exceeded 3900: ${chunk.length}`);
    }
    assert.equal(proseChunks.join(""), prose);

    const codeBody = Array.from({ length: 80 }, (_, i) => `const line_${i} = ${i};`).join("\n");
    const fenced = `Intro\n\n\`\`\`ts\n${codeBody}\n\`\`\`\n\nOutro`;
    const fencedChunks = chunkSlackMessage(fenced, 400);
    assert.ok(fencedChunks.length >= 3);
    for (const chunk of fencedChunks) {
      assert.ok(chunk.length <= 400, `fenced chunk exceeded 400: ${chunk.length}`);
      const fenceCount = chunk.match(/^```/gm)?.length ?? 0;
      assert.equal(fenceCount % 2, 0, `unbalanced code fence in chunk:\n${chunk}`);
    }
  });
});
