import type { ProviderDriverKind } from "@goat2/contracts";
import type * as Schema from "effect/Schema";
import { makeProviderClientRegistry as makeRegistry } from "@goat2/client/provider-meta";
import type { ProviderClientMeta } from "@goat2/client/provider-meta";

export type { ProviderIcon, ProviderIconGradient, ProviderEnvironmentField } from "@goat2/client/provider-meta";

export type ProviderSettingsSchema = { readonly fields: Readonly<Record<string, Schema.Top>> } & Schema.Top;

export interface ProviderClientDefinition extends ProviderClientMeta {
  readonly driverKind: ProviderDriverKind;
  readonly settingsSchema: ProviderSettingsSchema;
}

export function defineProviderClient<const Definition extends ProviderClientDefinition>(definition: Definition): Definition {
  return definition;
}

export interface ProviderClientRegistry {
  readonly definitions: ReadonlyArray<ProviderClientDefinition>;
  readonly get: (driverKind: ProviderDriverKind | undefined) => ProviderClientDefinition | undefined;
}

export function makeProviderClientRegistry(definitions: ReadonlyArray<ProviderClientDefinition>): ProviderClientRegistry {
  return makeRegistry(definitions);
}
