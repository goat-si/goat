// The clients share the builders of the work log's labels (@goat2/client runtime/work-log, runtime/shared and work-log,
// and describeUserInputResponder of @goat2/contracts), and those write finished English. localizeWorkLabel turns a label
// they built into the interface language. It matches only the shapes they produce, so a provider's or a person's own
// title comes back unchanged, and file names, queries, app names and numbers stay as they are.
import type { GoatMcpToolDefinition } from "@goat2/client/goat-mcp-tool-definition";
import { GOAT_MCP_TOOL_NAMES, resolveGoatMcpToolDefinition } from "@goat2/client/runtime/shared/goatMcpToolPresentation";
import { localizeDurationText } from "../durationText.ts";
import { hasWorkLabel } from "./groups/workLabels.ts";
import { getWebLocale, webT, type WebLocale, type WebTranslationKey, type WebTranslationVars } from "./index.ts";

type Translate = (key: WebTranslationKey, vars?: WebTranslationVars) => string;

const FIXED: ReadonlyMap<string, WebTranslationKey> = new Map<string, WebTranslationKey>([
  ["Ran", "workLabels.ran"],
  ["Declined", "workLabels.declined"],
  ["Ran command", "workLabels.ranCommand"],
  ["Running command", "workLabels.runningCommand"],
  ["Failed command", "workLabels.failedCommand"],
  ["Declined command", "workLabels.declinedCommand"],
  ["Stopped command", "workLabels.stoppedCommand"],
  ["Command", "backgroundWork.command"],
  ["File change", "workLabels.fileChange"],
  ["Searched files", "workLabels.searchedFiles"],
  ["Searching files", "workLabels.searchingFiles"],
  ["File search", "composer.fileSearch"],
  ["Searched the web", "workLabels.searchedWeb"],
  ["Web search", "workLabels.webSearch"],
  ["Listed files", "workLabels.listedFiles"],
  ["Listing files", "workLabels.listingFiles"],
  ["Read file", "workLabels.readFile"],
  ["Reading file", "workLabels.readingFile"],
  ["Checkpoint captured", "workLabels.checkpointCaptured"],
  ["Tool call", "workLabels.toolCall"],
  ["Tool", "workLabels.tool"],
  ["Approval requested", "workLabels.approvalRequested"],
  ["Answered questions", "workLabels.answeredQuestions"],
  ["Input requested", "workLabels.inputRequested"],
  ["Created thread", "chat.createdThread"],
  ["Thinking", "botHome.liveThinking"],
  ["Thought", "ux.runtime.summary.thought.one"],
  ["Computer use", "settings.section.computerUse"],
  ["Run JavaScript", "workLabels.runJavaScript"],
  ["Context compaction failed", "chat.contextCompactionFailed"],
  ["Context compaction stopped", "chat.contextCompactionStopped"],
  ["Compacting context", "chat.contextCompacting"],
  ["Context compacted", "chat.contextCompacted"],
  ["Provider error", "workLabels.providerError"],
  ["Usage limit reached", "sidebar.rowTooltip.usageLimit"],
  // How a run ended, when neither the host nor the engine gave a reason (timeline/projectThread.ts).
  ["The run ended without a result.", "workLabels.runNoResult"],
  ["The run was stopped.", "workLabels.runStopped"],
  ["The run failed.", "workLabels.runFailed"],
  // An approval without a prompt shows its request kind.
  ["command", "backgroundWork.command"],
  ["file-read", "workLabels.fileRead"],
  ["file-change", "workLabels.fileChange"],
  ["mcp-elicitation", "workLabels.mcpElicitation"],
  ["permission", "workLabels.permission"],
  // Computer use: a call's status, its summary and a settle wait's note.
  ["Running", "computerUse.status.running"],
  ["Done", "computerUse.status.succeeded"],
  ["Not settled", "computerUse.status.unsettled"],
  ["Failed", "computerUse.status.failed"],
  ["Denied", "computerUse.status.denied"],
  ["Stopped", "computerUse.status.stopped"],
  ["Click", "workLabels.cua.click"],
  ["Double-click", "workLabels.cua.doubleClick"],
  ["Right-click", "workLabels.cua.rightClick"],
  ["Drag", "workLabels.cua.drag"],
  ["Move the pointer", "workLabels.cua.movePointer"],
  ["Set a value", "workLabels.cua.setValue"],
  ["Choose a menu item", "workLabels.cua.menuItem"],
  ["Choose an option", "workLabels.cua.option"],
  ["Bring a window to the front", "workLabels.cua.bringToFront"],
  ["Force quit an app", "workLabels.cua.forceQuit"],
  ["Move a window", "workLabels.cua.moveWindow"],
  ["Look at a window", "workLabels.cua.lookAtWindow"],
  ["Wait for a window to settle", "workLabels.cua.waitForSettle"],
  ["Look at the desktop", "workLabels.cua.lookAtDesktop"],
  ["Zoom in", "workLabels.cua.zoomIn"],
  ["Check a window", "workLabels.cua.checkWindow"],
  ["List apps", "workLabels.cua.listApps"],
  ["List windows", "workLabels.cua.listWindows"],
  ["Read the accessibility tree", "workLabels.cua.accessibilityTree"],
  ["Read the screen size", "workLabels.cua.screenSize"],
  ["Read the pointer position", "workLabels.cua.pointerPosition"],
  ["Check permissions", "workLabels.cua.checkPermissions"],
  ["Run steps", "workLabels.cua.runSteps"],
  ["Run a script", "workLabels.cua.runScript"],
  ["Type text", "workLabels.cua.typeText"],
  ["Press a key", "workLabels.cua.pressKey"],
  ["Press a shortcut", "workLabels.cua.pressShortcut"],
  ["Scroll", "workLabels.cua.scroll"],
  ["Scroll down", "workLabels.cua.scrollDown"],
  ["Scroll up", "workLabels.cua.scrollUp"],
  ["Scroll left", "workLabels.cua.scrollLeft"],
  ["Scroll right", "workLabels.cua.scrollRight"],
  ["Open an app", "workLabels.cua.openApp"],
  ["Window did not settle before the deadline", "workLabels.settle.deadline"],
  ["Window closed before it settled", "workLabels.settle.closed"],
]);

/** Turn items without a label of their own show their type in words, as written or with a capital first letter. */
const ITEM_TYPES: ReadonlyMap<string, WebTranslationKey> = new Map<string, WebTranslationKey>([
  ["user message", "workLabels.item.userMessage"],
  ["assistant message", "workLabels.item.assistantMessage"],
  ["proposed plan", "workLabels.item.proposedPlan"],
  ["todo list", "workLabels.item.todoList"],
  ["run interrupt request", "workLabels.item.interruptRequest"],
  ["run interrupt result", "workLabels.item.interruptResult"],
  ["handoff", "chat.handoff"],
  ["fork", "workLabels.item.fork"],
  ["subagent", "chat.subagent"],
  ["secret request", "workLabels.item.secretRequest"],
  ["human handoff", "workLabels.item.humanHandoff"],
  ["notification", "settings.notifications.mode.notification"],
]);

const RESPONDERS: ReadonlyMap<string, WebTranslationKey> = new Map<string, WebTranslationKey>([
  ["expired", "timeline.status.expired"],
  ["cancelled", "timeline.status.cancelled"],
  ["dismissed by the user", "workLabels.responder.dismissed"],
  ["closed when its thread stopped or settled", "workLabels.responder.closed"],
  ["the user", "workLabels.responder.user"],
  ["an MCP client", "workLabels.responder.client"],
  ["another responder", "workLabels.responder.other"],
]);

const SETTLE_REASONS: ReadonlyMap<string, WebTranslationKey> = new Map<string, WebTranslationKey>([
  ["focus is private or unknown", "workLabels.settle.privateFocus"],
  ["Accessibility access is not granted", "workLabels.settle.noAccessibility"],
  ["the app is not approved", "workLabels.settle.appNotApproved"],
  ["the final read was incomplete", "workLabels.settle.incompleteRead"],
  ["observer unavailable", "workLabels.settle.observerUnavailable"],
  ["unsupported", "workLabels.settle.unsupported"],
]);

interface GoatLabel {
  readonly key: WebTranslationKey;
  /** The frame of a call that did not go through; none for the action, running and completed labels. */
  readonly frame?: WebTranslationKey;
}

interface GoatLabels {
  readonly whole: ReadonlyMap<string, GoatLabel>;
  /** What stands before a pull request's number, as in "Linked PR #12". */
  readonly beforeTarget: ReadonlyMap<string, GoatLabel>;
}

const TARGET_KEYS: Partial<Record<GoatMcpToolDefinition["summaryAction"], WebTranslationKey>> = {
  "link-pr": "workLabels.target.link-pr",
  "unlink-pr": "workLabels.target.unlink-pr",
  "watch-pr": "workLabels.target.watch-pr",
  "unwatch-pr": "workLabels.target.unwatch-pr",
};

let goatLabels: GoatLabels | undefined;

/** Every label of the shared GOAT tool definitions. A tool without a catalog phrase stays English (the test names it). */
function readGoatLabels(): GoatLabels {
  if (goatLabels) return goatLabels;
  const idByDefinition = new Map<GoatMcpToolDefinition, string>();
  for (const name of GOAT_MCP_TOOL_NAMES) {
    const definition = resolveGoatMcpToolDefinition(name);
    if (definition && !idByDefinition.has(definition)) idByDefinition.set(definition, name);
  }
  const whole = new Map<string, GoatLabel>();
  const beforeTarget = new Map<string, GoatLabel>();
  const add = (labels: Map<string, GoatLabel>, text: string, label: GoatLabel) => {
    if (!labels.has(text)) labels.set(text, label);
  };
  const addAll = (verbs: (definition: GoatMcpToolDefinition) => ReadonlyArray<string>, frame?: WebTranslationKey) => {
    for (const [definition, id] of idByDefinition) {
      const key = `workLabels.goat.${id}`;
      if (!hasWorkLabel(key)) continue;
      const framed = frame === undefined ? {} : { frame };
      const targetKey = TARGET_KEYS[definition.summaryAction];
      for (const verb of verbs(definition)) {
        add(whole, `${verb} ${definition.labels[3]}`, { key, ...framed });
        // A row that names the thread it read shortens the object (threadReadLabelPrefix).
        if (id === "goat_thread_read") add(whole, `${verb} thread`, { key: "workLabels.threadRead", ...framed });
        if (targetKey) add(beforeTarget, verb, { key: targetKey, ...framed });
      }
      if (frame === undefined) add(whole, definition.displayName, { key });
    }
  };
  // "Stopped watching a GOAT thread" is both a finished unwatch and an interrupted watch: the finished call wins.
  addAll(({ labels: [action, running, completed] }) => [action, running, completed]);
  addAll(({ labels: [action] }) => [`Failed to ${action.toLowerCase()}`], "workLabels.state.failed");
  addAll(({ labels: [action] }) => [`Declined to ${action.toLowerCase()}`], "workLabels.state.declined");
  addAll(({ labels: [, running] }) => [`Stopped ${running.toLowerCase()}`], "workLabels.state.stopped");
  goatLabels = { whole, beforeTarget };
  return goatLabels;
}

function localizeGoatLabel(label: string, t: Translate): string | null {
  const { whole, beforeTarget } = readGoatLabels();
  const framed = (goat: GoatLabel, vars?: WebTranslationVars) => {
    const action = t(goat.key, vars);
    return goat.frame === undefined ? action : t(goat.frame, { action });
  };
  const known = whole.get(label);
  if (known) return framed(known);
  const [, verb, target] = /^(.+) ((?:PR|MR) #\d+)$/u.exec(label) ?? [];
  const goat = verb === undefined ? undefined : beforeTarget.get(verb);
  return goat && target !== undefined ? framed(goat, { target }) : null;
}

const SENTENCE_WORDS =
  "the|a|an|and|or|all|this|that|these|those|its|my|your|our|from|in|into|of|on|at|to|for|with|by|about|as|is|are|if|then|before|after|again|through|across";
const STARTS_SENTENCE = new RegExp(`^(?:${SENTENCE_WORDS})\\s`, "u");
const HAS_SENTENCE_WORD = new RegExp(`(?:^|\\s)(?:${SENTENCE_WORDS})(?=\\s|$)`, "u");

/** Whether what follows a verb is a file or folder, and not the rest of a provider's sentence ("Read the docs in a.md"). */
function isPath(value: string): boolean {
  if (!/\s/u.test(value)) return true;
  const hasExtension = /\.[A-Za-z][A-Za-z0-9]{0,9}$/u.test(value);
  const reads = !HAS_SENTENCE_WORD.test(value);
  return /^(?:~?[\\/]|\.{1,2}[\\/]|[A-Za-z]:[\\/])/u.test(value) ? hasExtension || reads : hasExtension && reads;
}

/** Splits the "+2 more" off a label or a file name. */
function splitMore(text: string): { readonly item: string; readonly count: string | null } {
  const [, item, count] = /^(.+) \+([1-9]\d*) more$/u.exec(text) ?? [];
  return item === undefined || count === undefined ? { item: text, count: null } : { item, count };
}

const withMore = (item: string, count: string | null, t: Translate) =>
  count === null ? item : t("workLabels.more", { item, count });

const FILE_VERBS: ReadonlyMap<string, readonly [key: WebTranslationKey, variable: "file" | "path"]> = new Map([
  ["Read", ["workLabels.read", "file"]],
  ["Reading", ["workLabels.reading", "file"]],
  ["Listed", ["workLabels.listed", "path"]],
  ["Listing", ["workLabels.listing", "path"]],
  ["Changed", ["workLabels.changed", "file"]],
  ["Edited", ["workLabels.edited", "file"]],
  ["Created", ["workLabels.created", "file"]],
  ["Deleted", ["workLabels.deleted", "file"]],
  ["Moved", ["workLabels.moved", "file"]],
] as const);

function localizeSearch(label: string, t: Translate): string | null {
  const [, verb, what] = /^(Searched|Searching) (.+)$/u.exec(label) ?? [];
  if (what === undefined) return null;
  const done = verb === "Searched";
  const [, only] = /^in (.+)$/u.exec(what) ?? [];
  if (only !== undefined) {
    return isPath(only) ? t(done ? "workLabels.searchedTarget" : "workLabels.searchingTarget", { target: only }) : null;
  }
  if (STARTS_SENTENCE.test(what)) return null;
  const [, query = what, target] = /^(.+) in (\S+)$/u.exec(what) ?? [];
  const [, glob] = /^files (.+)$/u.exec(query) ?? [];
  if (glob !== undefined) {
    if (STARTS_SENTENCE.test(glob) || (/\s/u.test(glob) && !/[*?[{]/u.test(glob))) return null;
    return target === undefined
      ? t(done ? "workLabels.searchedGlob" : "workLabels.searchingGlob", { glob })
      : t(done ? "workLabels.searchedGlobIn" : "workLabels.searchingGlobIn", { glob, target });
  }
  return target === undefined
    ? t(done ? "workLabels.searched" : "workLabels.searching", { query })
    : t(done ? "workLabels.searchedIn" : "workLabels.searchingIn", { query, target });
}

/** One phrase about files: a read, a listing, a search or an edit, with its "+2 more". */
function localizeFileStep(label: string, t: Translate): string | null {
  const { item, count } = splitMore(label);
  const fixed = FIXED.get(item);
  if (fixed !== undefined) return withMore(t(fixed), count, t);
  const [, verb = "", name = ""] = /^(\w+) (.+)$/u.exec(item) ?? [];
  const file = FILE_VERBS.get(verb);
  if (file) return isPath(name) ? t(file[0], { [file[1]]: withMore(name, count, t) }) : null;
  const search = localizeSearch(item, t);
  if (search !== null) return withMore(search, count, t);
  return count !== null && isPath(item) ? withMore(item, count, t) : null;
}

// Languages that go on in lower case inside a sentence. Their phrases above all start with a word, never with a name.
const LOWER_CONTINUATION: ReadonlySet<WebLocale> = new Set<WebLocale>(["es", "fr", "pt-BR", "ru"]);

/** The steps of one command, "Searched foo in src, read a.ts", once every step is one the builder writes. */
function localizeFileSteps(label: string, t: Translate, locale: WebLocale): string | null {
  const steps = label.split(/, (?=(?:read|reading|listed|listing|searched|searching) )/u);
  if (steps.length === 1) return null;
  const phrases: string[] = [];
  for (const [index, step] of steps.entries()) {
    const phrase = localizeFileStep(index === 0 ? step : step.charAt(0).toUpperCase() + step.slice(1), t);
    if (phrase === null) return null;
    phrases.push(
      index > 0 && LOWER_CONTINUATION.has(locale) ? phrase.charAt(0).toLocaleLowerCase(locale) + phrase.slice(1) : phrase,
    );
  }
  return phrases.reduce((first, rest) => t("workLabels.joined", { first, rest }));
}

const EDIT_COUNT_KEYS = {
  one: "ux.runtime.summary.edit.one",
  few: "ux.runtime.summary.edit.few",
  many: "ux.runtime.summary.edit.many",
  other: "ux.runtime.summary.edit.other",
} as const;
const READ_COUNT_KEYS = {
  one: "ux.runtime.summary.read.one",
  few: "ux.runtime.summary.read.few",
  many: "ux.runtime.summary.read.many",
  other: "ux.runtime.summary.read.other",
} as const;

function pluralOf(count: number, locale: WebLocale): keyof typeof EDIT_COUNT_KEYS {
  const plural = new Intl.PluralRules(locale).select(count);
  return plural === "one" || plural === "few" || plural === "many" ? plural : "other";
}

const PROVIDER_RETRIES: ReadonlyArray<readonly [pattern: RegExp, key: WebTranslationKey]> = [
  [/^Retrying provider \((\d+(?:\/\d+)?)\)$/u, "workLabels.providerRetrying"],
  [/^Provider recovered \((\d+(?:\/\d+)?) retries\)$/u, "workLabels.providerRecovered"],
  [/^Provider error after (\d+(?:\/\d+)?) retries$/u, "workLabels.providerErrorAfter"],
  [/^Usage limit reached after (\d+(?:\/\d+)?) retries$/u, "workLabels.usageLimitAfter"],
  [/^Provider retry stopped \((\d+(?:\/\d+)?)\)$/u, "workLabels.providerRetryStopped"],
];

function localizeProgress(label: string, t: Translate, locale: WebLocale): string | null {
  const [, edited] = /^Changed (\d+) files$/u.exec(label) ?? [];
  if (edited !== undefined) return t(EDIT_COUNT_KEYS[pluralOf(Number(edited), locale)], { count: edited });
  // A read without a first path names no file, so its row says how many there were.
  const [, others] = /^Read file \+([1-9]\d*) more$/u.exec(label) ?? [];
  if (others !== undefined) {
    const count = Number(others) + 1;
    return t(READ_COUNT_KEYS[pluralOf(count, locale)], { count });
  }
  const [, before, after] = /^Context compacted (\S+) → (\S+) tokens$/u.exec(label) ?? [];
  if (before !== undefined && after !== undefined) return t("workLabels.compactedTokens", { before, after });
  for (const [pattern, key] of PROVIDER_RETRIES) {
    const progress = pattern.exec(label)?.[1];
    if (progress !== undefined) return t(key, { progress });
  }
  // The provider's own message stands before the delay and stays as it is.
  const [, message, delay] = /^((?:[\s\S]* )?)Retrying in (\d+(?:\.\d+)?m?s)\.$/u.exec(label) ?? [];
  return delay === undefined ? null : message + t("workLabels.retryingIn", { delay: localizeDurationText(delay, locale) });
}

function localizeLaunchFailure(label: string, t: Translate): string | null {
  const match = /^Failed to launch (?:"(.+?)"|a project thread)(?: on (.+?))?(?:: (.+))?$/u.exec(label);
  if (!match) return null;
  const [, title, host, reason] = match;
  const thread = title === undefined ? t("workLabels.projectThread") : t("workLabels.quotedThread", { title });
  if (host === undefined) {
    return reason === undefined ? t("workLabels.launchFailed", { thread }) : t("workLabels.launchFailedReason", { thread, reason });
  }
  return reason === undefined
    ? t("workLabels.launchFailedOn", { thread, host })
    : t("workLabels.launchFailedOnReason", { thread, host, reason });
}

const CLICK_KEYS = {
  Click: { element: "workLabels.cua.clickElement", at: "workLabels.cua.clickAt" },
  "Double-click": { element: "workLabels.cua.doubleClickElement", at: "workLabels.cua.doubleClickAt" },
  "Right-click": { element: "workLabels.cua.rightClickElement", at: "workLabels.cua.rightClickAt" },
} as const;

function localizeComputerUse(label: string, t: Translate): string | null {
  const [, click, element, x, y] = /^(Click|Double-click|Right-click) (?:element (\S+)|at (\S+), (\S+))$/u.exec(label) ?? [];
  if (click !== undefined) {
    const keys = CLICK_KEYS[click as keyof typeof CLICK_KEYS];
    return element === undefined ? t(keys.at, { x: x ?? "", y: y ?? "" }) : t(keys.element, { element });
  }
  const [, type, length] = /^(Type )?(\d+) characters?$/u.exec(label) ?? [];
  if (length !== undefined) {
    const one = length === "1";
    return type === undefined
      ? t(one ? "workLabels.cua.charactersOne" : "workLabels.cua.charactersOther", { count: length })
      : t(one ? "workLabels.cua.typeOne" : "workLabels.cua.typeOther", { count: length });
  }
  const [, keys] = /^Press (\S+)$/u.exec(label) ?? [];
  if (keys !== undefined) return t("workLabels.cua.press", { keys });
  const [, app] = /^Open (.+)$/u.exec(label) ?? [];
  // An app's name may hold spaces ("Visual Studio Code"); "Open pull requests" is somebody's title.
  if (app !== undefined) return /^\S+$/u.test(app) || (!/^[a-z]/u.test(app) && !HAS_SENTENCE_WORD.test(app)) ? t("chat.openNamed", { name: app }) : null;
  const [, pid, window] = /^Process (\d+)(?:, window (\d+))?$/u.exec(label) ?? [];
  if (pid !== undefined) {
    return window === undefined ? t("workLabels.cua.process", { pid }) : t("workLabels.cua.processWindow", { pid, window });
  }
  return localizeSettleNote(label, t);
}

function localizeSettleNote(label: string, t: Translate): string | null {
  const [, note] = /^Window did not settle: (.+)$/u.exec(label) ?? [];
  if (note === undefined) return null;
  const whole = SETTLE_REASONS.get(note);
  if (whole !== undefined) return t("workLabels.settle.failed", { reason: t(whole) });
  const [, name] = /^notification unsupported:(\S+)$/u.exec(note) ?? [];
  if (name !== undefined) {
    return t("workLabels.settle.failed", { reason: t("workLabels.settle.notificationUnsupported", { name }) });
  }
  // The checks behind a known reason, and a reason this list does not know, are the helper's own codes.
  const [, head = "", detail] = /^(.+?) \((.+)\)$/u.exec(note) ?? [];
  const known = SETTLE_REASONS.get(head);
  return known !== undefined && detail !== undefined
    ? t("workLabels.settle.failedDetail", { reason: t(known), detail })
    : t("workLabels.settle.failed", { reason: note });
}

function localizeResponder(text: string, t: Translate): string | null {
  const known = RESPONDERS.get(text);
  if (known !== undefined) return t(known);
  const [, client] = /^MCP client "(.+)"$/u.exec(text) ?? [];
  if (client !== undefined) return t("workLabels.responder.clientNamed", { name: client });
  const [, relayed, title, remote] = /^(the user, relayed by )?orchestrator "(.+)"( on another machine)?$/u.exec(text) ?? [];
  if (title === undefined) return null;
  if (relayed === undefined) {
    return t(remote === undefined ? "workLabels.responder.orchestrator" : "workLabels.responder.orchestratorRemote", { title });
  }
  return t(remote === undefined ? "workLabels.responder.relayed" : "workLabels.responder.relayedRemote", { title });
}

/** "Answered by an MCP client: its reason", the history line of a question an agent or a client answered. */
function localizeAnswerAttribution(label: string, t: Translate): string | null {
  const [, by, reason] =
    /^Answered by (the user|an MCP client|another responder|MCP client ".+?"|(?:the user, relayed by )?orchestrator ".+?"(?: on another machine)?): ([\s\S]*)$/u.exec(label) ?? [];
  const responder = by === undefined ? null : localizeResponder(by, t);
  return responder === null || reason === undefined ? null : t("workLabels.answeredBy", { responder, reason });
}

/** A work log label in the interface language. English, and any label the shared builders did not write, is unchanged. */
export function localizeWorkLabel(label: string, locale: WebLocale = getWebLocale()): string {
  if (locale === "en" || label === "") return label;
  const t: Translate = (key, vars) => webT(key, vars, locale);
  const fixed = FIXED.get(label) ?? ITEM_TYPES.get(label.charAt(0).toLowerCase() + label.slice(1));
  if (fixed !== undefined) return t(fixed);
  const [, skill] = /^Skill: (\S+)$/u.exec(label) ?? [];
  if (skill !== undefined) return t("workLabels.skill", { name: skill });
  return (
    localizeGoatLabel(label, t) ??
    localizeLaunchFailure(label, t) ??
    localizeProgress(label, t, locale) ??
    localizeResponder(label, t) ??
    localizeAnswerAttribution(label, t) ??
    localizeComputerUse(label, t) ??
    localizeFileSteps(label, t, locale) ??
    localizeFileStep(label, t) ??
    label
  );
}
