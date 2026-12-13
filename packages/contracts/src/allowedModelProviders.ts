import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";
import * as SchemaTransformation from "effect/SchemaTransformation";

export const MAX_ALLOWED_MODEL_PROVIDERS = 128;
export const MAX_ALLOWED_MODEL_PROVIDER_LEN = 128;

const ALLOWED_PROVIDER_ID_RE = /^[A-Za-z0-9._:-]+$/;

export function normalizeAllowedModelProvider(value: string): string | null {
  if (/[\u0000-\u001f\u007f]/u.test(value)) {
    return null;
  }
  const trimmed = value.trim();
  if (
    trimmed.length === 0 ||
    trimmed.length > MAX_ALLOWED_MODEL_PROVIDER_LEN ||
    !ALLOWED_PROVIDER_ID_RE.test(trimmed)
  ) {
    return null;
  }
  return trimmed;
}

const AllowedModelProviderEntry = Schema.String.check(
  Schema.makeFilter((value) => normalizeAllowedModelProvider(value) !== null),
).pipe(
  Schema.decodeTo(
    Schema.String,
    SchemaTransformation.transform({
      decode: (value) => normalizeAllowedModelProvider(value) ?? value,
      encode: (value) => value,
    }),
  ),
);

export const AllowedModelProvidersList = Schema.Array(AllowedModelProviderEntry).check(
  Schema.makeFilter((list) => list.length <= MAX_ALLOWED_MODEL_PROVIDERS),
);

export const AllowedModelProvidersSettingsFields = {
  allowedModelProviders: AllowedModelProvidersList.pipe(
    Schema.withDecodingDefault(Effect.succeed([])),
  ),
};

export const AllowedModelProvidersSettingsPatchFields = {
  allowedModelProviders: Schema.optionalKey(AllowedModelProvidersList),
};
