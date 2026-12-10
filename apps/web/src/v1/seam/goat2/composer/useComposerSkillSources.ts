// The composer's `$` skill sources for one thread, shared by the composer menu and the sent-message bubbles (owner bug
// 2026-12-04: a sent `$skill` showed as plain text on the desktop while the phone drew a chip). Lifted out of
// useComposerTriggerSources.ts unchanged: the same feeds, the same remote-machine rules and the same disabled lists,
// so a bubble draws a chip for exactly the skills the composer offers.
import { useEffect } from "react";
import type { GlobalSkillEntry, MachineRef } from "@goat2/contracts-rs";
import type { ComposerSkillEntry } from "../../../../composer/composerCatalogTypes.ts";
import type { HostClient } from "../../../../host/client.ts";
import {
  COMPOSER_SKILL_CATALOG_TTL_MS,
  ensureComposerSkillCatalogLoaded,
  useComposerSkillCatalogFeed,
  useOwnerSkillsScope,
} from "../composerSkillCatalogFeed.ts";
import {
  ensureGlobalSkillsLoaded,
  syncGlobalSkillsSettingsFromHost,
  useGlobalSkillsFeed,
} from "../globalSkillsFeed.ts";
import { useHostSettingsFeed } from "../hostSettingsFeed.ts";

export const WORKSPACE_CACHE_TTL_MS = 30_000;

const NO_GLOBAL_SKILLS: ReadonlyArray<GlobalSkillEntry> = [];

export interface ComposerSkillSourcesInput {
  readonly client: HostClient | null;
  readonly threadId: string | null;
  readonly cwd: string | null;
  /** The thread's machine when it runs on another one. */
  readonly threadMachine: MachineRef | null;
  /** The thread's machine, or the machine a new thread is aimed at. */
  readonly machine: MachineRef | null;
  /** Loads (or refreshes, 30 s TTL) the catalogs; the feeds are read either way. */
  readonly load: boolean;
  readonly globalSkillsOverride?: ReadonlyArray<GlobalSkillEntry> | null | undefined;
  readonly composerSkillsOverride?: ReadonlyArray<ComposerSkillEntry> | null | undefined;
  readonly disabledGlobalSkillsOverride?: ReadonlyArray<string> | undefined;
  readonly disabledBuiltInSkillsOverride?: ReadonlyArray<string> | undefined;
}

export interface ComposerSkillSources {
  readonly catalogSkills: ReadonlyArray<ComposerSkillEntry> | null;
  readonly globalSkills: ReadonlyArray<GlobalSkillEntry>;
  readonly disabledGlobalSkills: ReadonlyArray<string>;
  readonly disabledBuiltInSkills: ReadonlyArray<string>;
  /** Set when a remote thread's machine cannot list its skills here. */
  readonly remoteSkillsMachine: MachineRef | null;
  readonly loading: boolean;
}

export function useComposerSkillSources(input: ComposerSkillSourcesInput): ComposerSkillSources {
  const {
    client,
    threadId,
    cwd,
    threadMachine,
    machine,
    load,
    globalSkillsOverride,
    composerSkillsOverride,
    disabledGlobalSkillsOverride,
    disabledBuiltInSkillsOverride,
  } = input;
  const localCwd = machine ? null : cwd;
  const { liveSettings } = useHostSettingsFeed({
    onLiveFrame: (next, activeClient) => {
      syncGlobalSkillsSettingsFromHost(activeClient, next);
    },
  });
  const targetMachine = threadMachine ?? machine;
  const globalSkillsFeed = useGlobalSkillsFeed(client);
  const ownerSkillsScope = useOwnerSkillsScope(client, targetMachine, threadId);
  const composerSkillsFeed = useComposerSkillCatalogFeed(client, localCwd, ownerSkillsScope);

  // Lazy-refresh skill catalogs (30s TTL).
  // oxlint-disable-next-line goat/react-effect-budget -- reads the host's skill catalogs (an RPC) when a caller needs them
  useEffect(() => {
    if (!client) return;
    if (load && globalSkillsOverride === undefined && composerSkillsOverride === undefined) {
      // A remote thread (or new thread aimed at a remote machine): its machine's catalog (remoteSkills), else this one's without the thread (refused here).
      void ensureComposerSkillCatalogLoaded(client, localCwd, {
        threadId: machine && ownerSkillsScope === undefined ? null : threadId,
        maxAgeMs: COMPOSER_SKILL_CATALOG_TTL_MS,
        ...(ownerSkillsScope !== undefined ? { scope: ownerSkillsScope, machine: targetMachine } : {}),
      });
      void ensureGlobalSkillsLoaded(client, { maxAgeMs: WORKSPACE_CACHE_TTL_MS });
    }
  }, [load, client, localCwd, threadId, ownerSkillsScope, targetMachine, globalSkillsOverride, composerSkillsOverride]);

  // A thread on another machine (or a new thread aimed at one) runs that machine's skills, never this host's skill files.
  // With remoteSkills its own catalog replaces this one; otherwise only provider skills (the thread machine's catalog)
  // and GOAT's built-ins (on every host) stay, and with nothing left the skill trigger says why.
  const remoteSkillsMachine = ownerSkillsScope !== undefined ? null : machine;
  // Overrides are the caller's catalog for this thread (tests, a future owner-catalog route): taken as given.
  const catalogSkills =
    composerSkillsOverride !== undefined
      ? composerSkillsOverride
      : globalSkillsOverride !== undefined || remoteSkillsMachine !== null
        ? null
        : composerSkillsFeed.supported && composerSkillsFeed.skills.length > 0
          ? composerSkillsFeed.skills
          : null;
  // This machine's own skill files are never a remote thread's (the owner's catalog above lists its own).
  const globalSkills = globalSkillsOverride ?? (machine !== null ? NO_GLOBAL_SKILLS : globalSkillsFeed.skills);
  // These are this host's settings; an owner's catalog is already filtered by the owner's own (GOAT 1 ChatView.tsx:546).
  const ownerFiltered = ownerSkillsScope !== undefined;
  const disabledGlobalSkills = ownerFiltered
    ? []
    : (disabledGlobalSkillsOverride ?? globalSkillsFeed.disabledGlobalSkillsPatch ?? liveSettings?.disabledGlobalSkills ?? []);
  const disabledBuiltInSkills = ownerFiltered
    ? []
    : (disabledBuiltInSkillsOverride ?? globalSkillsFeed.disabledBuiltInSkillsPatch ?? liveSettings?.disabledBuiltInSkills ?? []);
  const loading =
    composerSkillsOverride !== undefined || globalSkillsOverride !== undefined
      ? false
      : composerSkillsFeed.loading || globalSkillsFeed.loading;
  return { catalogSkills, globalSkills, disabledGlobalSkills, disabledBuiltInSkills, remoteSkillsMachine, loading };
}
