import { createContext } from "react";
import type { usePrPeople } from "../../goat2/forge/usePrPeople";

export type PullRequestPeopleControls = ReturnType<typeof usePrPeople> & { reviewerAllowed: boolean; reviewerSearchable: boolean; reviewerDisabledReason: string; labelAllowed: boolean; labelDisabledReason: string; version: number; scopeKey: string; pending: boolean; blocked: boolean };
export const PullRequestPeopleContext = createContext<PullRequestPeopleControls | null>(null);
