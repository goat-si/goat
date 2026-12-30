import surfaces from "../sensitive-surfaces.json" with { type: "json" };

const { phrases, words, nameParts, cardParts } = surfaces.fieldLabels;

/**
 * Credential, card and identity labels (Korean, Chinese, Japanese and English) on a field's name, id, aria-label,
 * placeholder, title or accessible name. They stay outside rules.json, which is ASCII only.
 */
export const SENSITIVE_FIELD_LABEL_PATTERN = new RegExp("(?:" + phrases.join("|") + "|\\b(?:" + words.join("|") + ")\\b)", "i");
/** Parts of a field's name or label that name a secret, wherever they stand (userPasswd, client_secret). */
export const SENSITIVE_NAME_PART_PATTERN = new RegExp("(?:" + nameParts.join("|") + ")", "i");
/** The same for payment card fields. */
export const SENSITIVE_CARD_PART_PATTERN = new RegExp("(?:" + cardParts.join("|") + ")", "i");

/**
 * An instruction not to write a secret into the field ("현관 비밀번호는 여기 적지 마세요", "Do not write passwords here").
 * It must name the secret itself as what is not to be written, so a hint of a password field ("비밀번호 (공백은 입력하지
 * 마세요)", "Never share your password") does not match. Only the matched words are set aside: anything else in the hint
 * still counts. Used only while the field is empty, since a person can write a secret there all the same.
 * crates/goat2-host-screen/src/direct_cdp/redact.rs holds the same patterns.
 */
const SECRET_ENTRY_WARNING_PATTERN =
  /(?:비밀\s?번호|비번|인증\s?번호|주민\s?(?:등록\s?)?번호|카드\s?번호|계좌\s?번호|암호|패스워드|패스코드)(?:은|는|을|를|이나|나|\s?등은|\s?등을)\s?(?:절대로?\s?)?(?:(?:여기|이곳|이\s?칸|메모|댓글)(?:에는|에)?\s?)?(?:적|쓰|남기|넣|입력하|기입하|기재하|작성하)지\s?(?:마세요|마십시오|마시오|말아\s?주세요|말\s?것)|\b(?:do not|don['\u2019]t|never) (?:enter|type|write|include|put|leave) (?:(?:your|any|the|a) )?(?:(?:door|gate|entry|account|login|card) )?(?:passwords?|passcodes?|pin codes?|verification codes?|card numbers?) (?:here|in this (?:field|box|note)|in (?:the )?(?:notes?|comments?|messages?))\b/gi;

/** Whether a hint names a secret. empty: the field is known to hold nothing. */
export const labelNamesSecret = (hint: string, empty: boolean): boolean =>
  SENSITIVE_FIELD_LABEL_PATTERN.test(empty ? hint.replace(SECRET_ENTRY_WARNING_PATTERN, " ") : hint);
