import { secretSetting, SecretReference, type SourceControlProviderKind, type PullRequestAction, TrimmedNonEmptyString, TrimmedString } from "@goat/contracts";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";
import * as SchemaTransformation from "effect/SchemaTransformation";
import { UNKNOWN_SOURCE_CONTROL_CLIENT as pureUnknown, unknownRemoteProvider as pureUnknownRemoteProvider, recognizeRemoteWith as pureRecognizeRemoteWith, type SourceControlDefinition as PureDefinition, type SourceControlDefinitionRegistry as PureRegistry, type ParsedChangeRequest as PureParsed, type SourceControlMedia as PureMedia } from "@goat2/client/forge-definitions";

export * from "@goat2/client/forge-definitions";

// The v1 provider kind brand exists only at type level; built-in forge kinds are schema-valid strings.
export function brandForgeValue<T>(value: unknown): T { return value as T; }
export type SourceControlDefinition = Omit<PureDefinition<SourceControlProviderKind>, "changeRequestActions" | "changeRequestActionsWhenUnreported"> & { readonly changeRequestActions: ReadonlySet<PullRequestAction>; readonly changeRequestActionsWhenUnreported?: ReadonlySet<PullRequestAction>; readonly settings?: SourceControlHostSettingsSchema };
export type SourceControlDefinitionRegistry = PureRegistry<SourceControlDefinition>;
export type ParsedChangeRequest = PureParsed<SourceControlDefinition>;
export type SourceControlMedia = PureMedia<SourceControlDefinition>;
export const UNKNOWN_SOURCE_CONTROL_CLIENT = brandForgeValue<SourceControlDefinition>(pureUnknown);
export const recognizeRemoteWith = brandForgeValue<(definition: Pick<SourceControlDefinition, "recognizeRemote">, remoteUrl: string) => import("@goat/contracts").SourceControlProviderInfo | null>(pureRecognizeRemoteWith);
export const unknownRemoteProvider = brandForgeValue<(remote: import("@goat2/client/forge-definitions").GitRemoteHost) => import("@goat/contracts").SourceControlProviderInfo>(pureUnknownRemoteProvider);
export type SourceControlHostSettingsSchema = { readonly fields: Readonly<Record<string, Schema.Top>> } & Schema.Decoder<object>;

export const SourceControlHostName = TrimmedNonEmptyString.pipe(
  Schema.decodeTo(Schema.String, SchemaTransformation.toLowerCase()),
);

export const HostAccountChoice = Schema.Struct({
  account: Schema.optionalKey(TrimmedNonEmptyString),
  enabled: Schema.Boolean.pipe(Schema.withDecodingDefault(Effect.succeed(true))),
});
export type HostAccountChoice = typeof HostAccountChoice.Type;

/** Per-hostname settings of a host with `credentials`, keyed by lower-case hostname. */
export const hostCredentialSettingsFields = {
  hosts: Schema.Record(SourceControlHostName, HostAccountChoice).pipe(
    Schema.withDecodingDefault(Effect.succeed({})),
    Schema.annotateKey({ providerSettingsForm: { hidden: true } }),
  ),
  tokens: Schema.Record(SourceControlHostName, Schema.Union([TrimmedString, SecretReference])).pipe(
    Schema.withDecodingDefault(Effect.succeed({})),
    secretSetting,
    Schema.annotateKey({ providerSettingsForm: { hidden: true } }),
  ),
};

export const HostCredentialSettings = Schema.Struct(hostCredentialSettingsFields);
export type HostCredentialSettings = typeof HostCredentialSettings.Type;


export function readSourceControlHostSettings<S extends SourceControlHostSettingsSchema>(
  schema: S,
  saved: unknown,
): S["Type"] {
  const decode = Schema.decodeUnknownOption(schema as Schema.Decoder<S["Type"]>);
  const decoded = decode(saved ?? {});
  if (decoded._tag === "Some") return decoded.value;
  const fallback = decode({});
  if (fallback._tag === "Some") return fallback.value;
  throw new Error("A source control host settings schema must decode an empty object.");
}
