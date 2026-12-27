// What the screens say about a project server.
import type { ProjectServer, ProjectServerStatus } from "@goat2/contracts-rs";
import { webT, type WebLocale, type WebTranslationKey } from "../i18n/index.ts";
import "../i18n/groups/projectServers.ts";

export const STATUS_KEY: Readonly<Record<ProjectServerStatus, WebTranslationKey>> = {
  starting: "projectServers.status.starting", running: "projectServers.status.running", stopped: "projectServers.status.stopped", crashed: "projectServers.status.crashed",
};

const REASON_KEY: Readonly<Record<string, WebTranslationKey>> = {
  idle_timeout: "projectServers.ended.idle",
  memory_limit_exceeded: "projectServers.ended.memory",
  loopback_violation: "projectServers.ended.outside",
  loopback_unverified: "projectServers.ended.unverified",
  terminal_lost: "projectServers.ended.lost",
  start_failed: "projectServers.ended.startFailed",
};

/** Why it ended. null: it runs, a person or an agent stopped it, or the host gave no reason. */
export function endedText(server: ProjectServer, locale?: WebLocale): string | null {
  if (server.status === "running" || server.status === "starting") return null;
  const known = server.exitReason !== undefined && Object.hasOwn(REASON_KEY, server.exitReason) ? REASON_KEY[server.exitReason] : undefined;
  if (known) return webT(known, undefined, locale);
  if (server.exitReason === "stopped") return null;
  if (server.exitSignal !== undefined) return webT("projectServers.ended.signal", { signal: server.exitSignal }, locale);
  return server.exitCode === undefined ? null : webT("projectServers.ended.code", { code: server.exitCode }, locale);
}

export const memoryText = (bytes: number, locale?: WebLocale): string =>
  new Intl.NumberFormat(locale, { style: "unit", unit: "megabyte", maximumFractionDigits: 0 }).format(bytes / (1024 * 1024));

/** The address without what every server shares. */
export const addressText = (url: string): string => url.replace(/^https?:\/\//u, "").replace(/\/$/u, "");
