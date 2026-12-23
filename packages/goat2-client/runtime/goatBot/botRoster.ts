import { type BotProfile, MAIN_BOT_ID } from "@goat2/contracts";

export type BotRosterEntry =
  | { readonly kind: "main"; readonly profile: BotProfile | null }
  | { readonly kind: "member"; readonly profile: BotProfile };

const isMain = (bot: BotProfile) => bot.role === "main" || bot.botId === MAIN_BOT_ID;

const byCreation = (a: BotProfile, b: BotProfile) =>
  a.createdAt < b.createdAt ? -1 : a.createdAt > b.createdAt ? 1 : 0;

/** Main, then shown members, hidden members and deleted members, each oldest first. */
export function botRosterGroups(bots: ReadonlyArray<BotProfile>): {
  readonly main: BotProfile | null;
  readonly members: ReadonlyArray<BotProfile>;
  readonly hidden: ReadonlyArray<BotProfile>;
  readonly deleted: ReadonlyArray<BotProfile>;
} {
  const others = bots.filter((bot) => !isMain(bot)).sort(byCreation);
  return {
    main: bots.find(isMain) ?? null,
    members: others.filter((bot) => bot.state !== "deleted" && bot.hidden !== true),
    hidden: others.filter((bot) => bot.state !== "deleted" && bot.hidden === true),
    deleted: others.filter((bot) => bot.state === "deleted"),
  };
}

/** Main and the members a person keeps shown. Keeps a main entry before a server has created its profile. */
export function botRoster({
  supportsProfiles,
  bots,
}: {
  supportsProfiles: boolean;
  bots: ReadonlyArray<BotProfile> | undefined;
}): ReadonlyArray<BotRosterEntry> {
  if (!supportsProfiles || bots === undefined) return [{ kind: "main", profile: null }];
  const groups = botRosterGroups(bots);
  return [
    { kind: "main", profile: groups.main },
    ...groups.members.map((profile) => ({ kind: "member" as const, profile })),
  ];
}
