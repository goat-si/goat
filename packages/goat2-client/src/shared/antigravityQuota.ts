// Antigravity meters Gemini apart from the Claude and GPT models it also serves. A screen shows the Gemini quota only, and
// a single number is the Gemini week (owner, 2026-12-26). Aside usually runs external providers rather than its built-in
// subscription, so its built-in quota windows are never shown or treated as blocking (owner, 2026-12-29). Which windows
// stop a model is a separate question, answered here too.

interface QuotaWindow {
  readonly id: string;
  readonly label?: string | undefined;
  readonly modelIds?: ReadonlyArray<string> | undefined;
}

const ANTIGRAVITY = "antigravity";
const ASIDE = /^aside(?:[-_:].+)?$/i;
const GEMINI = /^\s*gemini/i;

const isGemini = (window: QuotaWindow): boolean => GEMINI.test(window.id) || GEMINI.test(window.label ?? "");
const isAside = (driver: string | undefined): boolean =>
  driver !== undefined && ASIDE.test(driver.trim());

/** The windows a screen may show for the driver. */
export function shownQuotaWindows<W extends QuotaWindow>(driver: string | undefined, windows: readonly W[]): readonly W[] {
  if (isAside(driver)) return [];
  return driver === ANTIGRAVITY ? windows.filter(isGemini) : windows;
}

/** The windows a single number may come from: for Antigravity the Gemini week, or another Gemini window when no week is
 * reported. */
export function summaryQuotaWindows<W extends QuotaWindow & { readonly kind: string }>(driver: string, windows: readonly W[]): readonly W[] {
  if (isAside(driver)) return [];
  if (driver !== ANTIGRAVITY) return windows;
  const shown = shownQuotaWindows(driver, windows);
  const weekly = shown.filter((window) => window.kind === "weekly");
  return weekly.length > 0 ? weekly : shown;
}

/** Antigravity meters Gemini Argon, Gemini Carbon, other Gemini, and Claude and GPT models apart. */
function quotaFamily(id: string): "shared" | "argon" | "carbon" | "gemini" {
  if (!id.startsWith("gemini")) return "shared";
  return id.includes("argon") ? "argon" : id.includes("carbon") ? "carbon" : "gemini";
}

/** The family an Antigravity model is metered in; null for an alias such as "fast", which can run on any of them. */
function modelFamily(model: string | null) {
  // A hub can prefix model ids, such as "ag/gemini-3.1-pro".
  const base = model?.slice(model.lastIndexOf("/") + 1);
  return base === undefined || !/^(gemini|claude|gpt)/.test(base) ? null : quotaFamily(base);
}

/** Each Antigravity quota blocks only the models it meters. An alias is held back by all of them. */
function limitsModel(window: Pick<QuotaWindow, "id">, model: string | null): boolean {
  const family = modelFamily(model);
  return family === null || quotaFamily(window.id) === family;
}

/** The windows that can stop the model on an account. Windows with explicit `modelIds` match those
 * models regardless of window `id`; account-level Antigravity windows partition by family, and
 * Gemini Argon/Carbon fall back to other account-level Gemini windows when none of their own exist. */
export function quotaWindowsForModel<W extends QuotaWindow>(driver: string, windows: readonly W[], model: string | null): readonly W[] {
  if (isAside(driver)) return [];
  if (driver !== ANTIGRAVITY) return windows;
  const scoped = windows.filter((window) => window.modelIds !== undefined);
  const account = windows.filter((window) => window.modelIds === undefined);
  const matchedScoped =
    model === null ? scoped : scoped.filter((window) => window.modelIds?.includes(model) === true);
  const ownAccount = account.filter((window) => limitsModel(window, model));
  const matchedAccount =
    ownAccount.length > 0 || modelFamily(model) === "shared"
      ? ownAccount
      : account.filter(isGemini);
  if (matchedScoped.length === 0) return matchedAccount;
  const matched = new Set<W>([...matchedAccount, ...matchedScoped]);
  return windows.filter((window) => matched.has(window));
}
