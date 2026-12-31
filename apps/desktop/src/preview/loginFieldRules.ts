// Which fields of a page can belong to a login. The page sends names and labels only, and main decides.
import { SENSITIVE_CARD_PART_PATTERN, SENSITIVE_FIELD_LABEL_PATTERN } from "@goat2/secret-redaction";
import type { LoginFieldHints } from "./guestLoginCapture.ts";

const PASSWORD_WORDS = /pass\s?(?:word|wd|phrase)|\b(?:pass|pwd|pw)\b|비밀\s*번호|비번|암호|패스\s*워드|密码|パスワード/giu;
const PIN = /(?:간편|결제|카드|계좌|출금|이체)\s*비밀\s*번호|\bm?pin\b/iu;
const CODE = /one\s?time|\b(?:otp|otc|totp|2fa|mfa)(?:\s?code)?\b|(?:verification|verify|security|auth(?:entication|enticator)?|access|confirmation|login|sign\s?in|sms|factor|digit|2fa|mfa)\s?code|\benter (?:\S+ ){0,3}code\b|^code$|인증\s*(?:번호|코드)|보안\s*(?:문자|코드)|验证码|認証コード|確認コード/iu;
const SEARCH = /\bsearch\b|검색|搜索|検索/iu;

const textOf = (value: unknown): string => (typeof value === "string" ? value.slice(0, 256) : "");
export const loginFieldOf = (value: unknown): LoginFieldHints | null => {
  if (typeof value !== "object" || value === null) return null;
  const raw = value as Record<string, unknown>;
  return {
    type: textOf(raw["type"]).toLowerCase(), autocomplete: textOf(raw["autocomplete"]).toLowerCase(), name: textOf(raw["name"]),
    id: textOf(raw["id"]), label: textOf(raw["label"]), inputMode: textOf(raw["inputMode"]).toLowerCase(),
    maxLength: typeof raw["maxLength"] === "number" ? raw["maxLength"] : -1,
  };
};

/** Each name and the label on its own, as written and with otpCode, OTPCode and otp1 taken apart. */
const readingsOf = ({ name, id, label }: LoginFieldHints): string[] => [name, id, label].flatMap((text) => {
  const words = text.replace(/[-_.[\]\s]+/gu, " ").trim();
  return [words, words.replace(/(?<=[a-z\d])(?=[A-Z])|(?<=[A-Z])(?=[A-Z][a-z])|(?<=[a-zA-Z])(?=\d)/gu, " ")];
});

const isShortNumber = ({ type, inputMode, maxLength }: LoginFieldHints): boolean =>
  maxLength > 0 && maxLength <= 8 && (type === "tel" || /^(?:numeric|decimal|tel)$/u.test(inputMode));

export const isOneTimeCodeField = (field: LoginFieldHints): boolean =>
  isShortNumber(field) || field.autocomplete.split(/\s+/u).includes("one-time-code") ||
  readingsOf(field).some((words) => CODE.test(words) || (field.type === "password" && /\bcode\b/iu.test(words)));

/** False for a card code, PIN, one-time code, identity number or search box, whatever its input type says. */
export const mayHoldLogin = (field: LoginFieldHints): boolean => {
  const isTiny = field.maxLength > 0 && field.maxLength <= 4;
  return !(isTiny || isOneTimeCodeField(field) || /(?:^|\s)cc-/u.test(field.autocomplete) || field.type === "search" ||
    readingsOf(field).some((words) => SEARCH.test(words) || PIN.test(words) || SENSITIVE_CARD_PART_PATTERN.test(words) ||
      SENSITIVE_FIELD_LABEL_PATTERN.test(words.replace(PASSWORD_WORDS, " "))));
};
