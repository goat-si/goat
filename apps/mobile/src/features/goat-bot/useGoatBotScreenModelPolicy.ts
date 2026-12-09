// S5c-C2: wires the bot model policy into GoatBotScreen (kept here so the screen stays small): the policy facts of the
// chat's thread, the provider catalog of its computer for model names and one-reply candidates, the bot's approved
// backups, and the member bot's pinned machine when the app knows it is away (B3) or still connecting.
import { useAtomValue } from "@effect/atom-react";
import type { PolicyModelSelection } from "@goat/client-runtime/goat2/bot-model-policy";
import type { BotProfile, EnvironmentId } from "@goat/contracts";
import { useMemo, type ReactNode } from "react";

import { useFormattingLocale } from "../../i18n/I18nProvider";
import { useEnvironments } from "../../state/environments";
import { environmentPresentations } from "../../state/presentation";
import { goatBotReplyCaptions, mobileDockLocale, useGoatBotModelDock, type ProviderCatalog } from "./GoatBotModelDock";
import { useMobileBotBackups, useMobileBotModelPolicy } from "./useMobileBotModelPolicy";

interface ScreenSession {
  readonly historyEnvironmentId: EnvironmentId | null;
  readonly threadId: string | null;
  readonly availability: string;
  readonly onRetryAvailability: () => void;
}

export interface GoatBotScreenModelPolicy {
  readonly dock: ReactNode;
  readonly holdsDraft: boolean;
  /** The dock says what the availability banner would (a member's machine away or connecting): show it once. */
  readonly replacesBanner: boolean;
  readonly captions: ReadonlyMap<string, string>;
  readonly locale: ReturnType<typeof mobileDockLocale>;
}

const NO_PROVIDERS: ReadonlyArray<{ readonly instanceId?: string; readonly displayName?: string; readonly models: ReadonlyArray<{ readonly slug: string; readonly name: string }> }> = [];

export function useGoatBotScreenModelPolicy(input: {
  readonly visible: boolean;
  readonly session: ScreenSession;
  readonly member: BotProfile | null;
  readonly onOpenProviderSettings: (environmentId: EnvironmentId, instanceId: string) => void;
  readonly onOpenBotSettings: () => void;
}): GoatBotScreenModelPolicy {
  const { session, member } = input;
  const environmentId = input.visible ? session.historyEnvironmentId : null;
  const locale = mobileDockLocale(useFormattingLocale());
  const policy = useMobileBotModelPolicy(environmentId, input.visible ? session.threadId : null);
  const providersByEnvironment = useAtomValue(environmentPresentations.providersByEnvironmentAtom);
  const { environments } = useEnvironments();
  const providers = (environmentId !== null ? providersByEnvironment.get(environmentId) : undefined) ?? NO_PROVIDERS;
  const backups = useMobileBotBackups(policy.facts.refusal !== null ? environmentId : null, member?.botId ?? "main");
  const catalog = useMemo<ProviderCatalog>(() => {
    const provider = (id: string) => providers.find((p) => p.instanceId === id);
    return {
      name: (id) => provider(id)?.displayName?.trim() || id,
      modelName: (s: PolicyModelSelection) =>
        provider(s.instanceId)?.models.find((m) => m.slug === s.model)?.name || s.model,
      models: (id) => provider(id)?.models.map((m) => m.slug) ?? [],
    };
  }, [providers]);
  // Transient connecting uses the zero-shift horizontal sweep; the dock stays for real offline + refusals.
  const away = member !== null && session.availability === "offline";
  const machineName = member !== null ? environments.find((e) => e.environmentId === member.environmentId)?.label ?? null : null;
  const { dock, holdsDraft } = useGoatBotModelDock({
    policy,
    threadId: session.threadId,
    machine: away ? { name: machineName, state: "offline" } : null,
    approvedFallbacks: backups.backups?.approvedFallbacks ?? [],
    catalog,
    locale,
    onReconnect: session.onRetryAvailability,
    onOpenProviderSettings: (instanceId) => {
      if (environmentId !== null) input.onOpenProviderSettings(environmentId, instanceId);
    },
    onOpenBotSettings: input.onOpenBotSettings,
  });
  const captions = useMemo(
    () => goatBotReplyCaptions(policy.facts, catalog, locale),
    [policy.facts, catalog, locale],
  );
  return { dock, holdsDraft, replacesBanner: away, captions, locale };
}
