import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";

const TurnCompleteNotificationMode = Schema.Literals(["off", "unfocused", "long_only", "always"]);
const AgentNotificationScope = Schema.Literals(["all_agents", "owned_agents_only"]);

const QuietHoursSettings = Schema.Struct({
  enabled: Schema.Boolean,
  start: Schema.String,
  end: Schema.String,
  timezone: Schema.optionalKey(Schema.String),
});

export const HostNotificationSettingsSchema = Schema.Struct({
  agentScope: Schema.optionalKey(AgentNotificationScope),
  quietHours: Schema.optionalKey(QuietHoursSettings),
  turnCompleteMode: TurnCompleteNotificationMode,
  phoneDelivery: Schema.optionalKey(Schema.Literals(["always", "when_away"])),
  phoneOnlyWhenAway: Schema.optionalKey(Schema.Boolean),
  awayAfterSecs: Schema.Int.check(Schema.isGreaterThanOrEqualTo(5), Schema.isLessThanOrEqualTo(3600)),
  heldEscalationSecs: Schema.Int.check(Schema.isGreaterThanOrEqualTo(0), Schema.isLessThanOrEqualTo(300)),
  muteExemptNeedsYou: Schema.Boolean,
  hidePreviews: Schema.optionalKey(Schema.Boolean),
});

const DEFAULT_NOTIFICATION_SETTINGS = {
  turnCompleteMode: "unfocused" as const,
  phoneDelivery: "always" as const,
  phoneOnlyWhenAway: false,
  awayAfterSecs: 60,
  heldEscalationSecs: 30,
  muteExemptNeedsYou: true,
  hidePreviews: false,
};

export const NotificationSettingsFields = {
  notifications: HostNotificationSettingsSchema.pipe(
    Schema.withDecodingDefault(Effect.succeed(DEFAULT_NOTIFICATION_SETTINGS)),
  ),
};

export const NotificationSettingsPatchFields = {
  notifications: Schema.optionalKey(HostNotificationSettingsSchema),
};
