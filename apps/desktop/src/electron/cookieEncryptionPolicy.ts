// Alignment with the Electron EnableCookieEncryption security fuse (apps/desktop/scripts/electron-fuses-config.ts).
// Packaged desktop builds enable EnableCookieEncryption at build time so Chromium encrypts its cookie database
// with OS-backed storage. Launching a packaged binary with Chromium's plaintext cookie or mock-store switches
// would silently weaken that guarantee, so main.ts rejects those switches before app.whenReady().
//
// Zero runtime dependencies and pure ASCII so the desktop boot chunk stays within its size and Latin-1 budgets.

export const COOKIE_ENCRYPTION_FUSE_REQUIRED = true as const;
export const ERR_COOKIE_ENCRYPTION_DOWNGRADE = "ERR_COOKIE_ENCRYPTION_DOWNGRADE" as const;

export interface CookieCommandLineLike {
  hasSwitch(name: string): boolean;
  getSwitchValue(name: string): string;
}

export interface CookieEncryptionPolicyInput {
  readonly argv: readonly string[];
  readonly isPackaged: boolean;
  readonly commandLine?: CookieCommandLineLike;
  readonly log: (line: string) => void;
  readonly exit: (code: number) => void;
}

export interface CookieEncryptionPolicyResult {
  readonly ok: boolean;
  readonly enforced: boolean;
  readonly violations: readonly string[];
}

function stripOuterQuotes(value: string): string {
  const trimmed = value.trim();
  if (trimmed.length >= 2) {
    const first = trimmed[0];
    const last = trimmed[trimmed.length - 1];
    if ((first === '"' && last === '"') || (first === "'" && last === "'")) {
      return trimmed.slice(1, -1).trim();
    }
  }
  return trimmed;
}

function normalizeFlagToken(token: string): string {
  return token.trim().toLowerCase();
}

function pushUnique(out: string[], item: string): void {
  if (!out.includes(item)) out.push(item);
}

/**
 * Inspects process argv and Electron's app.commandLine for Chromium switches that downgrade
 * cookie encryption to plaintext or an unencrypted mock backend.
 */
export function detectInsecureCookieSwitches(
  argv: readonly string[],
  commandLine?: CookieCommandLineLike,
): readonly string[] {
  const violations: string[] = [];

  for (let i = 0; i < argv.length; i += 1) {
    const raw = argv[i] ?? "";
    const normalized = normalizeFlagToken(raw);
    if (normalized === "--") break;

    if (normalized === "--password-store") {
      const next = argv[i + 1];
      if (typeof next === "string" && stripOuterQuotes(next).toLowerCase() === "basic") {
        pushUnique(violations, "--password-store=basic");
      }
      continue;
    }

    if (normalized.startsWith("--password-store=")) {
      const value = stripOuterQuotes(raw.slice(raw.indexOf("=") + 1)).toLowerCase();
      if (value === "basic") {
        pushUnique(violations, "--password-store=basic");
      }
      continue;
    }

    if (normalized === "--use-mock-keychain" || normalized.startsWith("--use-mock-keychain=")) {
      pushUnique(violations, "--use-mock-keychain");
    }
  }

  if (commandLine) {
    const storeValue = stripOuterQuotes(commandLine.getSwitchValue("password-store") ?? "").toLowerCase();
    if (storeValue === "basic") {
      pushUnique(violations, "--password-store=basic");
    }
    if (commandLine.hasSwitch("use-mock-keychain")) {
      pushUnique(violations, "--use-mock-keychain");
    }
  }

  return violations;
}

/**
 * Fails closed before app.whenReady() when a packaged build is launched with switches that
 * undermine the EnableCookieEncryption Electron fuse.
 */
export function enforcePackagedCookieEncryptionPolicy(
  input: CookieEncryptionPolicyInput,
): CookieEncryptionPolicyResult {
  const violations = detectInsecureCookieSwitches(input.argv, input.commandLine);
  if (violations.length === 0) {
    return { ok: true, enforced: input.isPackaged, violations };
  }

  const joined = violations.join(", ");
  if (!input.isPackaged) {
    input.log(
      `${ERR_COOKIE_ENCRYPTION_DOWNGRADE}: unpackaged run detected cookie encryption downgrade switch (${joined})`,
    );
    return { ok: true, enforced: false, violations };
  }

  input.log(
    `${ERR_COOKIE_ENCRYPTION_DOWNGRADE}: packaged build refuses cookie encryption downgrade switch (${joined})`,
  );
  input.exit(1);
  return { ok: false, enforced: true, violations };
}
