import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";
import { GoatBotAlerts } from "./channelBotAttention.ts";
import { ModelSelection } from "./modelSelection.ts";

const routing = Schema.Literals(["session", "reception"]);
export const ProactiveLevel = Schema.Literals(["off", "briefings_only", "balanced", "proactive"]);
/** What is known about a listed channel: the connection it was found on, its name and who added it. */
export const ProactiveWatchedChannel = Schema.Struct({
  source: Schema.Literals(["threads", "github", "slack", "discord"]),
  id: Schema.String,
  connectionId: Schema.optionalKey(Schema.String),
  name: Schema.optionalKey(Schema.String),
  addedBy: Schema.Literals(["person", "bot"]),
  addedAtMs: Schema.Number,
});
export const ProactiveSourcesSettings = Schema.Struct({
  threadsEnabled: Schema.Boolean.pipe(Schema.withDecodingDefault(Effect.succeed(true))),
  githubEnabled: Schema.Boolean.pipe(Schema.withDecodingDefault(Effect.succeed(true))),
  slackEnabled: Schema.Boolean.pipe(Schema.withDecodingDefault(Effect.succeed(false))),
  slackChannelIds: Schema.Array(Schema.String).pipe(Schema.withDecodingDefault(Effect.succeed([]))),
  discordEnabled: Schema.Boolean.pipe(Schema.withDecodingDefault(Effect.succeed(false))),
  discordChannelIds: Schema.Array(Schema.String).pipe(Schema.withDecodingDefault(Effect.succeed([]))),
  // Absent until there is something to say. The host keeps them when a client leaves them out.
  channels: Schema.optionalKey(Schema.Array(ProactiveWatchedChannel)),
  removedChannels: Schema.optionalKey(Schema.Array(Schema.String)),
  channelsChosen: Schema.optionalKey(
    Schema.Array(Schema.Literals(["threads", "github", "slack", "discord"])),
  ),
});
export const ProactiveBotSettings = Schema.Struct({
  enabled: Schema.Boolean.pipe(Schema.withDecodingDefault(Effect.succeed(false))),
  proactivityLevel: ProactiveLevel.pipe(Schema.withDecodingDefault(Effect.succeed("balanced" as const))),
  morningBriefingEnabled: Schema.Boolean.pipe(Schema.withDecodingDefault(Effect.succeed(true))),
  morningBriefingTime: Schema.String.pipe(Schema.withDecodingDefault(Effect.succeed("08:30"))),
  morningBriefingWeekdays: Schema.Array(Schema.Int).pipe(
    Schema.withDecodingDefault(Effect.succeed([1, 2, 3, 4, 5])),
  ),
  timezone: Schema.optionalKey(Schema.String),
  contextualNudgesEnabled: Schema.Boolean.pipe(Schema.withDecodingDefault(Effect.succeed(true))),
  paused: Schema.Boolean.pipe(Schema.withDecodingDefault(Effect.succeed(false))),
  pausedUntilMs: Schema.optionalKey(Schema.Number),
  sources: ProactiveSourcesSettings.pipe(
    Schema.withDecodingDefault(
      Effect.succeed({
        threadsEnabled: true,
        githubEnabled: true,
        slackEnabled: false,
        slackChannelIds: [],
        discordEnabled: false,
        discordChannelIds: [],
      }),
    ),
  ),
  mutedRepos: Schema.Array(Schema.String).pipe(Schema.withDecodingDefault(Effect.succeed([]))),
  mutedChannels: Schema.Array(Schema.String).pipe(Schema.withDecodingDefault(Effect.succeed([]))),
  mutedProjects: Schema.Array(Schema.String).pipe(Schema.withDecodingDefault(Effect.succeed([]))),
  dailyTokenBudget: Schema.Int.pipe(Schema.withDecodingDefault(Effect.succeed(50_000))),
  nudgeCooldownMinutes: Schema.Int.pipe(Schema.withDecodingDefault(Effect.succeed(30))),
});
export const DEFAULT_PROACTIVE_BOT_SETTINGS = {
  enabled: false,
  proactivityLevel: "balanced" as const,
  morningBriefingEnabled: true,
  morningBriefingTime: "08:30",
  morningBriefingWeekdays: [1, 2, 3, 4, 5],
  contextualNudgesEnabled: true,
  paused: false,
  sources: {
    threadsEnabled: true,
    githubEnabled: true,
    slackEnabled: false,
    slackChannelIds: [] as string[],
    discordEnabled: false,
    discordChannelIds: [] as string[],
  },
  mutedRepos: [] as string[],
  mutedChannels: [] as string[],
  mutedProjects: [] as string[],
  dailyTokenBudget: 50_000,
  nudgeCooldownMinutes: 30,
};
export const GoatBotSettingsFields = {
  goatBotAlerts: GoatBotAlerts.pipe(
    Schema.withDecodingDefault(Effect.succeed("needs_you" as const)),
  ),
  goatBotModelSelection: Schema.NullOr(ModelSelection).pipe(
    Schema.withDecodingDefault(Effect.succeed(null)),
  ),
  goatBotSessionRouting: routing.pipe(
    Schema.withDecodingDefault(Effect.succeed("session" as const)),
  ),
  proactiveBot: ProactiveBotSettings.pipe(
    Schema.withDecodingDefault(Effect.succeed(DEFAULT_PROACTIVE_BOT_SETTINGS)),
  ),
};
export const GoatBotSettingsPatchFields = {
  goatBotAlerts: Schema.optionalKey(GoatBotAlerts),
  goatBotModelSelection: Schema.optionalKey(Schema.NullOr(ModelSelection)),
  goatBotSessionRouting: Schema.optionalKey(routing),
  proactiveBot: Schema.optionalKey(ProactiveBotSettings),
};
