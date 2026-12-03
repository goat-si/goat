// Skills and slash commands a probe reports (GOAT 1 provider status lists).
// Shapes: v1 packages/contracts/src/server.ts:131-156 @916b5ccc1b2 (ServerProviderSlashCommand,
// ServerProviderSkill). goat2-contracts has no probe fields for them yet; the Rust side keeps them in
// goat2_engine_sdk::catalog until the contract fields land.

export interface ProviderSlashCommand {
  readonly name: string;
  readonly description?: string;
  readonly input?: { readonly hint: string };
}

export interface ProviderSkill {
  readonly name: string;
  readonly description?: string;
  readonly path: string;
  readonly scope?: string;
  readonly enabled: boolean;
  readonly displayName?: string;
  readonly shortDescription?: string;
  /** Claude disable-model-invocation: only users can invoke. */
  readonly userInvocationOnly?: boolean;
  /** Claude user-invocable:false: only agents can invoke. */
  readonly userInvocable?: boolean;
}

/**
 * Probe result fields. A probe with `cwd` reports that folder's lists (v1 `snapshotForCwd`); without
 * one, the machine lists (v1 machine snapshot). `catalogError` stands in for both lists when a cwd
 * read failed: v1 failed that workspace snapshot and kept the previous one (pi/status.ts:343).
 */
export type ProbeCatalog =
  | { readonly skills: ReadonlyArray<ProviderSkill>; readonly slashCommands: ReadonlyArray<ProviderSlashCommand> }
  | { readonly catalogError: string };

/** Copy readonly catalog commands at the mutable generated probe contract boundary. */
export function probeCatalogFields(catalog: ProbeCatalog) {
  return "catalogError" in catalog
    ? catalog
    : { skills: catalog.skills, slashCommands: [...catalog.slashCommands] };
}

/** v1 packages/provider-core/src/server/snapshotProbe.ts:63-66. */
export const COMPACT_SLASH_COMMAND: ProviderSlashCommand = {
  name: "compact",
  description: "Summarize the conversation and reduce context usage",
};

/** v1 provider-opencode/src/server/status.ts:274-277. */
export function trimOptional(value: string | null | undefined): string | undefined {
  const trimmed = value?.trim();
  return trimmed && trimmed.length > 0 ? trimmed : undefined;
}
