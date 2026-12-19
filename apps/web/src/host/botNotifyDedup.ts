// Moved to @goat2/client (botNotifyDedup.ts, Part 3 slice 5B) so Web and the phone share it; this path keeps Web's imports.
export {
  BOT_NO_REPLY_HOLD_MAX_BYTES,
  BOT_RESULT_SEED_RANGES_KEPT,
  USER_REQUEST_MESSAGE_ID_PREFIX,
  botNoReplyEchoAnswerStart,
  botResultWatermarkSeed,
  couldBeBotNoReplyPlaceholderPrefix,
  createBotNotifyDeduper,
  createBotResultWatermarks,
  isBotNoReplyPlaceholder,
  normalizeBotBubbleText,
  stripLeadingNoReplyEcho,
  userMessageIdForRequest,
  type BotNotifyDeduper,
  type BotResultWatermarkSeed,
  type BotResultWatermarks,
} from "@goat2/client";
