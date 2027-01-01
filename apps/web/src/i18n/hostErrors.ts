// Localize only GOAT's known client-generated messages at presentation; unknown host text stays intact.
import { workspaceAppNames, workspaceRefusalOfText, type WorkspaceRefusal } from "../workspace-transfer/workspaceRefusal.ts";
import { webT, type WebLocale, type WebTranslationKey } from "./index";

const EXACT: Readonly<Record<string, WebTranslationKey>> = {
  "Lost the connection to the host before it answered.": "hostError.disconnected",
  "Lost the connection before the host answered. The action may have completed; check its state before trying again.": "hostError.disconnectedUnknown",
  "Not connected to the host.": "context.offline",
  "The host did not take this.": "app.hostRefused",
  "Timed out waiting for the host to respond.": "hostError.timeout",
  "No answer from the host yet; it may still apply. Check before trying again.": "hostError.timeoutUnknown",
  "The previous thread start is still pending. Wait for its result before starting another.": "hostError.startPending",
  "No answer from the host yet.": "hostError.noAnswer",
  "Timed out waiting for diff response from the host.": "hostError.diffTimeout",
  "Remote machine is unavailable.": "hostError.remoteUnavailable",
  "Could not connect to this machine.": "hostError.machineConnectFailed",
  "The host answered with the wrong frame.": "hostError.wrongFrame",
  "Invalid history page bounds.": "hostError.historyBounds",
  "Agent history request cancelled.": "hostError.historyCancelled",
  "Too much terminal input is queued.": "hostError.terminalQueueFull",
  "Terminal input was interrupted.": "hostError.terminalInterrupted",
  "The host answered list_refs without refs.": "hostError.missingRefs",
  "The host answered search_threads without results.": "hostError.missingSearch",
  "The host answered locate_thread without a location.": "hostError.missingLocation",
  "Aside is not set up on this machine yet. Open Aside, sign in and connect a provider, then check again.": "hostError.asideNotSetUp",
  "The Aside browser is closed. Open Aside, then check again.": "hostError.asideClosed",
  "Aside is signed out. Sign in inside Aside, or run `aside login` for a remote host, then check again.": "hostError.asideSignedOut",
  "The Aside app is installed, but its CLI is not. Install the CLI in Aside under Settings > Developers, then check again.": "hostError.asideCliMissing",
  // The status of a provider connected in Aside.
  "Sign in again": "hostError.asideSignInAgain",
};

const PATTERNS: ReadonlyArray<{ readonly pattern: RegExp; readonly key: WebTranslationKey; readonly variable: "request" | "machine" | "account" | "version" | "provider" }> = [
  { pattern: /^This thread may have started\. Check the sidebar for it\. This draft cannot be started again, but you can start a different draft\. Request key: ([\s\S]+)$/, key: "hostError.startUnknown", variable: "request" },
  { pattern: /^The previous action may have completed\. Check its state before trying again\. Request key: ([\s\S]+)$/, key: "hostError.actionUnknown", variable: "request" },
  { pattern: /^This host runs an older GOAT 2; update it to use remote Files, terminal and Git on ([\s\S]+)\.$/, key: "hostError.updateRemote", variable: "machine" },
  { pattern: /^Update the GOAT 2 host this app is connected to before deleting or archiving threads on ([\s\S]+)\.$/, key: "hostError.updateDelete", variable: "machine" },
  // The account is " (u0)", or empty from a host that does not name it.
  { pattern: /^This Aside account is signed out((?: \(u\d+\))?)\. Models of connected providers still work\./, key: "hostError.asideAccountSignedOut", variable: "account" },
  { pattern: /^This Aside account is signed out((?: \(u\d+\))?), but another account on this machine is signed in\./, key: "hostError.asideOtherAccount", variable: "account" },
  { pattern: /^Aside CLI (\S+) is too old for GOAT\./, key: "hostError.asideCliOutdated", variable: "version" },
  { pattern: /^The (.{1,48}) sign-in in Aside has expired\./, key: "hostError.asideProviderExpired", variable: "provider" },
];

const ELECTRON_IPC_PREFIX = /^Error invoking remote method '[^']+':\s*(?:Error:\s*)?/u;

function stripElectronIpcPrefix(raw: string): string {
  const stripped = raw.replace(ELECTRON_IPC_PREFIX, "").trimStart();
  return stripped.length > 0 ? stripped : raw;
}

export function workspaceRefusalMessage(refusal: WorkspaceRefusal, locale?: WebLocale): string {
  if (!refusal.receiver || !refusal.connectors.length) return webT("hostError.workspaceProtected", undefined, locale);
  const vars = { apps: workspaceAppNames(refusal.connectors), name: refusal.receiver };
  return webT(refusal.kind === "blocked" ? "hostError.workspaceBlocked" : "hostError.workspaceConsent", vars, locale);
}

export function localizeHostError(message: string, locale?: WebLocale, context?: { readonly remoteMachineName: string }): string {
  const cleaned = stripElectronIpcPrefix(message);
  const unexpected = /^Host returned an unexpected (fleet_update_check|fleet_update_apply|opencodex_sync|ssh_host_prepare) response\.$/.exec(cleaned);
  if (unexpected?.[1]) return webT("hostError.unexpectedResponse", { operation: unexpected[1] }, locale);
  const workspace = workspaceRefusalOfText(cleaned);
  if (workspace !== null) return workspaceRefusalMessage(workspace, locale);
  const remoteMachineName = context?.remoteMachineName;
  const prefix = remoteMachineName ? `${remoteMachineName} did not answer in ` : null;
  if (remoteMachineName && prefix && cleaned.startsWith(prefix)) {
    const timeout = /^(0|[1-9]\d*) s\.$/.exec(cleaned.slice(prefix.length));
    if (timeout?.[1]) return webT(Number(timeout[1]) === 1 ? "hostError.machineTimeoutOne" : "hostError.machineTimeoutOther", { machine: remoteMachineName, seconds: timeout[1] }, locale);
  }
  const key = Object.hasOwn(EXACT, cleaned) ? EXACT[cleaned] : undefined;
  if (key !== undefined) return webT(key, undefined, locale);
  for (const entry of PATTERNS) {
    const match = entry.pattern.exec(cleaned);
    if (match?.[1] !== undefined) return webT(entry.key, { [entry.variable]: match[1] }, locale);
  }
  return cleaned;
}
