// Which account a cloud start uses. A person picks a row. Code picks only an account that is open, has its credential and is not at
// a limit.
import type { CloudAgentAccountAccess, CloudAgentAlternative, CloudAgentCapabilities, CloudAgentProviderIdKnown, CloudAgentProviderOverview, MachineRef } from "@goat2/contracts-rs";
import { cloudProviderMeta, knownCloudProvider } from "./cloudProviders.ts";

export interface CloudTarget {
  readonly providerId: CloudAgentProviderIdKnown;
  readonly providerInstanceId: string;
  /** The machine that holds the account. null: this machine. */
  readonly machine: MachineRef | null;
}

export interface MachineOverview {
  readonly machine: MachineRef | null;
  readonly providers: ReadonlyArray<CloudAgentProviderOverview>;
}

export type AccountStanding = "ready" | "limited" | "closed" | "credential_missing";

export interface CloudAccountRow {
  readonly key: string;
  readonly target: CloudTarget;
  readonly provider: string;
  readonly driver: string;
  readonly account: string;
  readonly standing: AccountStanding;
  /** The host's sentence about a closed or limited account. */
  readonly why: string | null;
  readonly until: string | null;
}

export interface CloudConnectRow {
  readonly key: string;
  readonly providerId: CloudAgentProviderIdKnown;
  readonly provider: string;
  readonly driver: string;
  readonly machine: MachineRef | null;
}

export const cloudTargetKey = (target: CloudTarget): string => [target.machine?.nodeId ?? "", target.providerId, target.providerInstanceId].join("\u0000");

export const sameCloudTarget = (a: CloudTarget | null, b: CloudTarget | null): boolean =>
  a === b || (a !== null && b !== null && cloudTargetKey(a) === cloudTargetKey(b));

export function accountStanding(account: CloudAgentAccountAccess): AccountStanding {
  if (account.state === "credential_missing") return "credential_missing";
  // A state this version does not know is not taken for an open account.
  if (account.state !== "ready" || account.health?.status === "closed") return "closed";
  return account.health?.status === "cooldown" ? "limited" : "ready";
}

/** A person may use an account at its limit, as for a thread, because the limit may have ended. */
export const canPickAccount = (standing: AccountStanding): boolean => standing === "ready" || standing === "limited";

const usable = (overview: MachineOverview) =>
  overview.providers.flatMap((provider) => {
    const providerId = knownCloudProvider(provider.providerId);
    return provider.available && providerId ? [{ provider, providerId }] : [];
  });

export const offersCloud = (overview: MachineOverview): boolean => usable(overview).length > 0;

export function accountRows(overview: MachineOverview): CloudAccountRow[] {
  return usable(overview).flatMap(({ provider, providerId }) => provider.accounts.map((account) => {
    const meta = cloudProviderMeta(providerId);
    const target: CloudTarget = { providerId, providerInstanceId: account.providerInstanceId, machine: overview.machine };
    return {
      key: cloudTargetKey(target), target, provider: meta.label, driver: meta.driver,
      account: account.displayName?.trim() || account.providerInstanceId,
      standing: accountStanding(account),
      why: account.health?.diagnosticReason ?? null,
      until: account.health?.cooldownUntil ?? null,
    };
  }));
}

/** Providers a person has to connect first: they work here and have no account. */
export function connectRows(overview: MachineOverview): CloudConnectRow[] {
  return usable(overview).flatMap(({ provider, providerId }) => {
    const meta = cloudProviderMeta(providerId);
    return provider.accounts.length > 0 ? [] : [{
      key: [overview.machine?.nodeId ?? "", providerId].join("\u0000"), providerId, provider: meta.label, driver: meta.driver, machine: overview.machine,
    }];
  });
}

export function findAccount(overviews: ReadonlyArray<MachineOverview>, target: CloudTarget): CloudAccountRow | null {
  return overviews.flatMap(accountRows).find((row) => sameCloudTarget(row.target, target)) ?? null;
}

/** What the target's account can do. An account can do less than its provider, depending on how it signs in. */
export function capabilitiesOf(overviews: ReadonlyArray<MachineOverview>, target: CloudTarget): CloudAgentCapabilities | null {
  const holder = overviews.find((overview) => (overview.machine?.nodeId ?? null) === (target.machine?.nodeId ?? null));
  const provider = holder?.providers.find((entry) => entry.providerId === target.providerId);
  const account = provider?.accounts.find((entry) => entry.providerInstanceId === target.providerInstanceId);
  return account?.capabilities ?? provider?.capabilities ?? null;
}

/** The account to propose when a person has not picked one: the host's own choice, only while it is open and not at a limit. */
export function defaultCloudTarget(overviews: ReadonlyArray<MachineOverview>): CloudTarget | null {
  for (const overview of overviews) {
    const open = accountRows(overview).filter((row) => row.standing === "ready");
    for (const { provider, providerId } of usable(overview)) {
      const row = open.find((candidate) => candidate.target.providerId === providerId && candidate.target.providerInstanceId === provider.selectedInstanceId);
      if (row) return row.target;
    }
  }
  return null;
}

export interface CloudSwitch { readonly row: CloudAccountRow; readonly coversAll: boolean; readonly missing: ReadonlyArray<string> }

/** The suggested accounts a person can switch to now, those that reach everything first. */
export function switchRows(overviews: ReadonlyArray<MachineOverview>, machine: MachineRef | null, alternatives: ReadonlyArray<CloudAgentAlternative>): CloudSwitch[] {
  const rows = alternatives.flatMap((alternative) => {
    const providerId = knownCloudProvider(alternative.providerId);
    const row = providerId && findAccount(overviews, { providerId, providerInstanceId: alternative.providerInstanceId, machine });
    return row && canPickAccount(row.standing) ? [{ row, coversAll: alternative.coversAll, missing: alternative.missingRepos }] : [];
  });
  return rows.sort((a, b) => Number(b.coversAll) - Number(a.coversAll));
}
