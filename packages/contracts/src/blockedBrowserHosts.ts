import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";
import * as SchemaTransformation from "effect/SchemaTransformation";

export function normalizeBlockedBrowserHost(value: string): string | null {
  const input = value.trim();
  if (!input || /[\s/@?#\\]/u.test(input)) return null;
  if (
    input.startsWith("[")
      ? !/^\[[\da-f:.]+\](?::\d+)?$/i.test(input)
      : !/^[^:]+(?::\d+)?$/.test(input)
  )
    return null;
  try {
    return new URL(`http://${input}/`).hostname.replace(/\.$/, "") || null;
  } catch {
    return null;
  }
}

const BlockedBrowserHost = Schema.String.check(
  Schema.makeFilter((value) => normalizeBlockedBrowserHost(value) !== null),
).pipe(
  Schema.decodeTo(
    Schema.String,
    SchemaTransformation.transform({
      decode: (value) => normalizeBlockedBrowserHost(value) ?? value,
      encode: (value) => value,
    }),
  ),
);

/** Where browser captures hide passwords and secrets. */
export const BrowserCaptureRedaction = Schema.Literals(["all", "skip-localhost", "off"]);
export type BrowserCaptureRedaction = typeof BrowserCaptureRedaction.Type;

export const BlockedBrowserSettingsFields = {
  enableAgentBrowserAccess: Schema.Boolean.pipe(Schema.withDecodingDefault(Effect.succeed(true))),
  blockedBrowserHosts: Schema.Array(BlockedBrowserHost).pipe(
    Schema.withDecodingDefault(Effect.succeed([])),
  ),
  browserCaptureRedaction: BrowserCaptureRedaction.pipe(
    Schema.withDecodingDefault(Effect.succeed("skip-localhost" as const)),
  ),
};
export const BlockedBrowserSettingsPatchFields = {
  enableAgentBrowserAccess: Schema.optionalKey(Schema.Boolean),
  blockedBrowserHosts: Schema.optionalKey(Schema.Array(BlockedBrowserHost)),
  browserCaptureRedaction: Schema.optionalKey(BrowserCaptureRedaction),
};
