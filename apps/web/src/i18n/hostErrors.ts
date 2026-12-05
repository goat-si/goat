// Localize only GOAT's known client-generated messages at presentation; unknown host text stays intact.
import { webT, type WebLocale, type WebTranslationKey } from "./index";

const EXACT: Readonly<Record<string, WebTranslationKey>> = {
  "Lost the connection to the host before it answered.": "hostError.disconnected",
  "Lost the connection before the host answered. The action may have completed; check its state before trying again.": "hostError.disconnectedUnknown",
  "Not connected to the host.": "context.offline",
  "Timed out waiting for the host to respond.": "hostError.timeout",
  "No answer from the host yet; it may still apply. Check before trying again.": "hostError.timeoutUnknown",
  "The previous thread start is still pending. Wait for its result before starting another.": "hostError.startPending",
  "No answer from the host yet.": "hostError.noAnswer",
  "Timed out waiting for diff response from the host.": "hostError.diffTimeout",
  "Remote machine is unavailable.": "hostError.remoteUnavailable",
  "Could not connect to this machine.": "hostError.machineConnectFailed",
  "The host answered with the wrong frame.": "hostError.wrongFrame",
};

const PATTERNS: ReadonlyArray<{ readonly pattern: RegExp; readonly key: WebTranslationKey; readonly variable: "request" | "machine" }> = [
  { pattern: /^This thread may have started\. Check the sidebar for it\. This draft cannot be started again, but you can start a different draft\. Request key: ([\s\S]+)$/, key: "hostError.startUnknown", variable: "request" },
  { pattern: /^The previous action may have completed\. Check its state before trying again\. Request key: ([\s\S]+)$/, key: "hostError.actionUnknown", variable: "request" },
  { pattern: /^This host runs an older GOAT 2; update it to use remote Files, terminal and Git on ([\s\S]+)\.$/, key: "hostError.updateRemote", variable: "machine" },
  { pattern: /^Update the GOAT 2 host this app is connected to before deleting or archiving threads on ([\s\S]+)\.$/, key: "hostError.updateDelete", variable: "machine" },
];

export function localizeHostError(message: string, locale?: WebLocale): string {
  const key = EXACT[message];
  if (key) return webT(key, undefined, locale);
  for (const entry of PATTERNS) {
    const match = entry.pattern.exec(message);
    if (match?.[1] !== undefined) return webT(entry.key, { [entry.variable]: match[1] }, locale);
  }
  return message;
}
