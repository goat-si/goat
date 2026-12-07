import { isProductionApp, isProductionRust, normalizeRepoPath, rustProductionMask } from "./ratchet-source.ts";
import type { RatchetFinding } from "./ratchets.ts";
import { OS_SIDE_EFFECT_ALLOWLIST } from "./os-side-effect-allowlist.ts";

/**
 * docs/design/os-side-effects.md: GOAT never surprises the person at the OS level. Each pattern is an API that can
 * raise an OS prompt, open a window or app, take focus, make a sound, keep the machine awake, install a background
 * item or listen beyond loopback. Every production call site is either listed in OS_SIDE_EFFECT_ALLOWLIST with the
 * rule and why it runs only after a person's action (or an agent tool call the person allowed), or it fails the
 * `os-side-effect-apis` ratchet. A pattern match is a prompt for review, not proof of a violation.
 *
 * Limits (review r1, kept on purpose): this is a text scan, so a call through an alias (`import { shell as s }`, a
 * function passed by reference) is not seen, string literals naming an API count, and the cap is per file, so replacing
 * an allowed call with a different one in the same file passes. Reviews of listed files still read their call sites; the
 * scan catches the common case, a new direct call in a new place.
 */
export interface OsSideEffectPattern {
  readonly rule: string;
  readonly pattern: RegExp;
  /** Paths the pattern does not apply to (e.g. the browser enforces user activation there). */
  readonly skip?: RegExp;
}

const WEB = /^apps\/web\//u;
export const OS_SIDE_EFFECT_PATTERNS: readonly OsSideEffectPattern[] = [
  { rule: "OS-TCC", pattern: /\bCGRequestScreenCaptureAccess\b|\bAXIsProcessTrustedWithOptions\b|\baskForMediaAccess\s*\(|\bisTrustedAccessibilityClient\s*\(\s*true\b|\brequestAccess\s*\(\s*for\s*:|\bSFSpeechRecognizer\s*\.\s*requestAuthorization\b|\bCBCentralManager\s*\(|\bgetUserMedia\s*\(|\bAEDeterminePermissionToAutomateTarget\b|\bNSAppleScript\s*\(|["'`/]osascript["'`]/gu },
  { rule: "OS-KEYCHAIN", pattern: /\/usr\/bin\/security\b|\bfind-(?:generic|internet)-password\b|\bSecItemCopyMatching\b|\bkeyring::Entry\b|\bsafeStorage\s*\.\s*\w+|\bkeytar\b/gu },
  { rule: "OS-LISTEN", pattern: /\bIpv[46]Addr::UNSPECIFIED\b|["'`]0\.0\.0\.0(?::\d+)?["'`]|["'`]\[::\](?::\d+)?["'`]|\bnet\s*\.\s*Listen(?:Packet|UDP|TCP)?\s*\(|\bListenAndServe(?:TLS)?\s*\(/gu },
  { rule: "OS-LOCALNET", pattern: /\bjoin_multicast_v[46]\b|\bListenMulticastUDP\b|224\.0\.0\.251/gu },
  { rule: "OS-FOCUS", pattern: /\bsteal\s*:\s*true\b|\bactivateIgnoringOtherApps\b|\bactivate\s*\(\s*ignoringOtherApps\s*:\s*true|\bNSApp(?:lication\s*\.\s*shared)?\s*\.\s*activate\s*\(|\bdock\s*\.\s*(?:show|bounce)\s*\(|\.\s*moveTop\s*\(|\bsetActivationPolicy\s*\(\s*\.regular\b/gu },
  { rule: "OS-LAUNCH", pattern: /\bshell\s*\.\s*open(?:External|Path)\s*\(|\bopen::that\w*\s*\(|\bwebbrowser::open\b|["'`]xdg-open["'`]|["'`]explorer(?:\.exe)?["'`]|\bCommand::new\s*\(\s*"open"\s*\)|\bexec\s*\.\s*Command(?:Context)?\s*\([^)]*?"(?:open|xdg-open|explorer\.exe|rundll32)"|\bNSWorkspace\s*\.\s*shared\s*\.\s*open\s*\(|\bShellExecute(?:Ex)?W?\b|\bcommand\s*:\s*["'`]open["'`]/gu },
  { rule: "OS-ELEVATE", pattern: /\brunas(?:\.exe)?\b|-Verb\s+RunAs\b|\brequireAdministrator\b|\bpkexec\b|["'`]sudo["'`]|with administrator privileges|\bSMJobBless\b|\bAuthorizationExecuteWithPrivileges\b/giu },
  { rule: "OS-BACKGROUND", pattern: /\bsetLoginItemSettings\s*\(|\bSMAppService\b|LaunchAgents/gu },
  { rule: "OS-SLEEP", pattern: /\bpowerSaveBlocker\b|\bcaffeinate\b|\bIOPMAssertionCreate\w*|\bSetThreadExecutionState\b|systemd-inhibit/gu },
  { rule: "OS-NOTIFY", pattern: /\bnew\s+(?:window\s*\.\s*)?Notification\s*\(|\bNotification\s*\.\s*requestPermission\b|notify-send|\bUNUserNotificationCenter\b|\bNSUserNotification\b/gu },
  { rule: "OS-SOUND", pattern: /\bnew\s+Audio\s*\(|\bafplay\b|\bNSSound\b|\bNSBeep\b|\bshell\s*\.\s*beep\s*\(/gu },
  { rule: "OS-DEVTOOLS", pattern: /["'`]\/usr\/bin\/(?:git|python3?|make|clang|xcrun|xcodebuild)["'`]|["'`]xcrun["'`]/gu },
  { rule: "OS-CLIPBOARD", pattern: /\bclipboard\s*\.\s*write(?:Text|Image|Buffer|HTML|RTF|Bookmark)?\s*\(|\bNSPasteboard\b|["'`]pbcopy["'`]|\barboard::/gu, skip: WEB },
];

const SWIFT = /^apps\/desktop\/native\/.+\.swift$/u;
const GO = /^pen\/.+\.go$/u;
/** Production sources this ratchet reads: Rust crates, app TS/JS outside apps/mobile, desktop Swift helpers, Pen Go. */
export function isOsSideEffectSource(filePath: string): boolean {
  const file = normalizeRepoPath(filePath);
  if (file.startsWith("apps/mobile/") || /(?:^|\/)(?:tests?|testdata|fixtures?|Tests)\//u.test(file)) return false;
  if (SWIFT.test(file)) return true;
  if (GO.test(file)) return !file.endsWith("_test.go") && !/\/[a-z]+test\//u.test(file);
  return isProductionRust(file) || isProductionApp(file);
}

/**
 * Blank // and block comments of a C-like language (TS/JS, Swift, Go) without moving offsets or lines; strings,
 * template and raw literals are kept, since an opener's name (`"xdg-open"`) is the signal.
 */
export function maskCLikeComments(text: string, nested = false, rawBackquote = false): string {
  const out = text.split("");
  const blank = (a: number, b: number) => { for (let k = a; k < b; k++) if (text[k] !== "\n") out[k] = " "; };
  for (let i = 0; i < text.length;) {
    const c = text[i];
    if (c === "/" && text[i + 1] === "/") { const end = text.indexOf("\n", i); const stop = end < 0 ? text.length : end; blank(i, stop); i = stop; continue; }
    if (c === "/" && text[i + 1] === "*") {
      // Swift block comments nest; TS/JS and Go ones end at the first */.
      let depth = 1; let k = i + 2;
      while (k < text.length && depth > 0) {
        if (nested && text.startsWith("/*", k)) { depth++; k += 2; } else if (text.startsWith("*/", k)) { depth--; k += 2; } else k++;
      }
      blank(i, k); i = k; continue;
    }
    if (c === '"' || c === "'" || c === "`") {
      const quote = c; i++;
      // Go raw strings (backquotes) have no escapes; everywhere else a backslash escapes the next character.
      const escapes = !(rawBackquote && quote === "`");
      while (i < text.length && text[i] !== quote) { if (escapes && text[i] === "\\") i++; else if (quote !== "`" && text[i] === "\n") break; i++; }
      i++; continue;
    }
    i++;
  }
  return out.join("");
}

/** OS side-effect API call sites in one production file, beyond its allowlist cap. */
export function analyzeOsSideEffects(filePath: string, text: string): RatchetFinding[] {
  const file = normalizeRepoPath(filePath);
  if (!isOsSideEffectSource(file)) return [];
  const code = file.endsWith(".rs") ? rustProductionMask(text, true) : maskCLikeComments(text, file.endsWith(".swift"), file.endsWith(".go"));
  const sites: RatchetFinding[] = [];
  for (const { rule, pattern, skip } of OS_SIDE_EFFECT_PATTERNS) {
    if (skip?.test(file)) continue;
    for (const m of code.matchAll(pattern)) {
      const line = (code.slice(0, m.index).match(/\n/gu)?.length ?? 0) + 1;
      sites.push({ ratchet: "os-side-effect-apis", file, line, detail: `${rule}: ${m[0]}` });
    }
  }
  sites.sort((a, b) => a.line - b.line);
  return sites.slice(OS_SIDE_EFFECT_ALLOWLIST[file]?.maxMatches ?? 0);
}
