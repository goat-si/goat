// The owner's public webhook address (HostSettings.publicWebhookBaseUrl) as routine rows read it.
import { createContext, use } from "react";
import { parsePublicWebhookBaseUrl, webhookAddress } from "@goat2/client/runtime/webhookAddress";
import type { RoutineWebhookSchedule } from "./types.ts";

export const PublicWebhookBaseContext = createContext<string | null>(null);

export function usePublicWebhookBase(): string | null {
  return use(PublicWebhookBaseContext);
}

const hookEndpoint = (path: string) => ({ path, url: null, hasSecret: false });

/** The URL a sender is given: an address the host reported, else the public base, else this window's address. */
export function shownWebhookUrl(
  schedule: Pick<RoutineWebhookSchedule, "webhookUrl" | "webhookPath">,
  publicBase: string | null,
): string | null {
  if (schedule.webhookPath && publicBase !== null && parsePublicWebhookBaseUrl(publicBase) !== null) {
    return webhookAddress(hookEndpoint(schedule.webhookPath), null, undefined, publicBase).address;
  }
  return schedule.webhookUrl ?? null;
}

const SAMPLE_ID = "%3Cid%3E";

/** What a routine's address looks like under base, or null while base is not a valid address. */
export function publicWebhookPreview(base: string): string | null {
  if (parsePublicWebhookBaseUrl(base) === null) return null;
  const { address } = webhookAddress(hookEndpoint("/v1/hooks/" + SAMPLE_ID), null, undefined, base);
  return address.slice(0, -SAMPLE_ID.length) + "<id>";
}
