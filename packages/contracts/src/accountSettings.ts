import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";

/** What running sessions do when a person switches their provider's account. */
export const RunningSessionSwitchPolicy = Schema.Literals(["ask", "restart", "keep"]);
export type RunningSessionSwitchPolicy = typeof RunningSessionSwitchPolicy.Type;

const AccountByDriver = Schema.Record(Schema.String, Schema.String);
const AccountsByDriver = Schema.Record(Schema.String, Schema.Array(Schema.String));

/** Settings about several accounts of one provider (crates/goat2-contracts/src/account_settings.rs). */
export const AccountSettingsFields = {
  driverDefaultAccounts: AccountByDriver.pipe(Schema.withDecodingDefault(Effect.succeed({}))),
  providerAccountOrder: AccountsByDriver.pipe(Schema.withDecodingDefault(Effect.succeed({}))),
  pausedAccounts: AccountsByDriver.pipe(Schema.withDecodingDefault(Effect.succeed({}))),
  automaticAccountSwitching: Schema.Boolean.pipe(Schema.withDecodingDefault(Effect.succeed(false))),
  excludeApiKeysFromAutoSwitch: Schema.Boolean.pipe(
    Schema.withDecodingDefault(Effect.succeed(true)),
  ),
  codexAllowExtraCredits: Schema.Boolean.pipe(Schema.withDecodingDefault(Effect.succeed(false))),
  runningSessionSwitchPolicy: Schema.optionalKey(RunningSessionSwitchPolicy),
  claudeOAuthUsageChecks: Schema.Boolean.pipe(Schema.withDecodingDefault(Effect.succeed(false))),
};

export const AccountSettingsPatchFields = {
  driverDefaultAccounts: Schema.optionalKey(AccountByDriver),
  providerAccountOrder: Schema.optionalKey(AccountsByDriver),
  pausedAccounts: Schema.optionalKey(AccountsByDriver),
  automaticAccountSwitching: Schema.optionalKey(Schema.Boolean),
  excludeApiKeysFromAutoSwitch: Schema.optionalKey(Schema.Boolean),
  codexAllowExtraCredits: Schema.optionalKey(Schema.Boolean),
  runningSessionSwitchPolicy: Schema.optionalKey(RunningSessionSwitchPolicy),
  claudeOAuthUsageChecks: Schema.optionalKey(Schema.Boolean),
};
