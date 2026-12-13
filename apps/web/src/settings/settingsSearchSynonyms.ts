// Bilingual EN/KO synonym aliases and compact token matching for GOAT 2 Settings search.
// Kept decoupled from settingsSearch.ts so synonym rules stay easy to maintain under the file-line budget.

export function normalizeSettingsQuery(raw: string): string {
  return raw
    .normalize("NFKD")
    .replace(/\p{Diacritic}/gu, "")
    .toLowerCase()
    .replace(/[^\p{L}\p{N}/_-]+/gu, " ")
    .trim()
    .replace(/\s+/g, " ");
}

/** Everyday Korean & English aliases so queries match across locales and spacing styles. */
const RAW_BILINGUAL_SYNONYMS: Readonly<Record<string, ReadonlyArray<string>>> = {
  비밀번호: ["password", "vault", "secrets", "credentials"],
  패스워드: ["password", "vault", "secrets"],
  암호: ["password", "vault", "secrets"],
  볼트: ["vault", "secrets"],
  금고: ["vault", "secrets"],
  시크릿: ["secrets", "vault"],
  자격증명: ["credentials", "secrets", "vault"],
  키체인: ["keychain", "passkeys", "vault", "secrets"],
  패스키: ["passkeys", "passkey", "vault"],
  토큰: ["token", "secrets", "api key"],
  컴퓨터: ["computer use", "cua", "desktop", "screen"],
  컴퓨터유즈: ["computer use", "cua"],
  컴퓨터사용: ["computer use", "cua"],
  컴퓨터조작: ["computer use", "cua"],
  화면: ["screen", "computer use", "snapshot"],
  커서: ["cursor", "computer use"],
  폰: ["phone", "phone use", "devices", "iphone", "android"],
  폰유즈: ["phone use", "devices", "phone"],
  폰사용: ["phone use", "devices", "phone"],
  휴대폰: ["phone", "devices"],
  스마트폰: ["phone", "devices"],
  아이폰: ["iphone", "ios", "devices"],
  아이패드: ["ipad", "ios", "devices"],
  안드로이드: ["android", "devices"],
  시뮬레이터: ["simulator", "devices"],
  에뮬레이터: ["emulator", "devices"],
  디바이스: ["devices", "phone"],
  브라우저: ["browser", "agent browser"],
  확장: ["extension", "chrome extension"],
  확장프로그램: ["extension", "chrome extension"],
  크롬: ["chrome", "chrome extension"],
  크롬확장: ["chrome extension"],
  브라우저확장: ["chrome extension"],
  차단: ["blocked", "blocked hosts", "browser"],
  모델: ["models", "providers"],
  프로바이더: ["providers", "models"],
  키: ["api key", "keybindings", "secrets"],
  api키: ["api key", "providers", "secrets"],
  메모리: ["memory"],
  기억: ["memory"],
  저장: ["storage", "disk", "memory"],
  저장소: ["storage", "memory"],
  저장공간: ["storage", "disk"],
  디스크: ["disk", "storage"],
  알림: ["notifications", "alerts", "sound"],
  소리: ["sound", "notifications"],
  단축키: ["shortcuts", "keybindings", "hotkey"],
  음성: ["voice", "dictation", "microphone"],
  마이크: ["microphone", "voice"],
  다크모드: ["dark", "theme", "appearance"],
  라이트모드: ["light", "theme", "appearance"],
  테마: ["theme", "appearance"],
  글꼴: ["font", "typography"],
  폰트: ["font", "typography"],
  언어: ["language", "locale"],
  플릿: ["fleet"],
  원격: ["remote", "machines", "fleet"],
  권한: ["permissions", "accessibility", "screen recording"],
  계정: ["account", "sign in"],
  로그인: ["sign in", "login", "account"],
  vault: ["secrets", "password", "볼트"],
  password: ["secrets", "vault", "비밀번호"],
  extension: ["chrome extension", "browser", "확장"],
  phone: ["devices", "iphone", "android", "폰"],
  hotkey: ["shortcuts", "keybindings", "keyboard", "단축키"],
  hotkeys: ["shortcuts", "keybindings", "keyboard", "단축키"],
  keybind: ["shortcuts", "keybindings", "keyboard", "단축키"],
  keybinds: ["shortcuts", "keybindings", "keyboard", "단축키"],
  keybinding: ["shortcuts", "keybindings", "keyboard", "단축키"],
  keybindings: ["shortcuts", "keybindings", "keyboard", "단축키"],
  keymap: ["shortcuts", "keybindings", "keyboard", "단축키"],
  shortcut: ["shortcuts", "keybindings", "keyboard", "단축키"],
  shortcuts: ["shortcuts", "keybindings", "keyboard", "단축키"],
  bridge: ["chrome extension", "native messaging", "bridge", "browser"],
  "chrome bridge": ["chrome extension", "native messaging", "bridge", "browser"],
  "native messaging": ["native messaging", "chrome extension", "bridge"],
  브릿지: ["chrome extension", "native messaging", "bridge", "browser"],
  브리지: ["chrome extension", "native messaging", "bridge", "browser"],
  네이티브: ["native messaging", "chrome extension", "bridge"],
  메시징: ["native messaging", "chrome extension", "bridge"],
  "네이티브 메시징": ["native messaging", "chrome extension", "bridge"],
  mirroring: ["cursor", "agent cursor", "computer use", "mirroring"],
  미러링: ["cursor", "agent cursor", "computer use", "mirroring"],
  "agent cursor": ["cursor", "agent cursor", "computer use", "mirroring"],
};

const BILINGUAL_SYNONYM_MAP: ReadonlyMap<string, ReadonlyArray<string>> = new Map(
  Object.entries(RAW_BILINGUAL_SYNONYMS).map(([key, values]) => [
    normalizeSettingsQuery(key),
    values.map(normalizeSettingsQuery).filter((v) => v.length > 0),
  ]),
);

export function compactSearchValue(value: string): string {
  return value.replace(/\s+/g, "");
}

export function queryMatchesSynonym(
  normalizedQuery: string,
  fields: ReadonlyArray<string>,
  compactFields: ReadonlyArray<string>,
): boolean {
  const compactQuery = compactSearchValue(normalizedQuery);
  const aliases = BILINGUAL_SYNONYM_MAP.get(normalizedQuery) ?? BILINGUAL_SYNONYM_MAP.get(compactQuery);
  if (!aliases) return false;
  return aliases.some((alias) => {
    const compactAlias = compactSearchValue(alias);
    return (
      fields.some((field) => field.includes(alias)) ||
      (compactAlias.length >= 2 && compactFields.some((field) => field.includes(compactAlias)))
    );
  });
}

export function tokenMatchesSearchFields(
  token: string,
  fields: ReadonlyArray<string>,
  compactFields: ReadonlyArray<string>,
): boolean {
  if (fields.some((field) => field.includes(token))) return true;
  const compactToken = compactSearchValue(token);
  if (compactToken.length >= 2 && compactFields.some((field) => field.includes(compactToken))) return true;
  const aliases = BILINGUAL_SYNONYM_MAP.get(token) ?? BILINGUAL_SYNONYM_MAP.get(compactToken);
  if (!aliases) return false;
  return aliases.some((alias) => {
    const compactAlias = compactSearchValue(alias);
    return (
      fields.some((field) => field.includes(alias)) ||
      (compactAlias.length >= 2 && compactFields.some((field) => field.includes(compactAlias)))
    );
  });
}
