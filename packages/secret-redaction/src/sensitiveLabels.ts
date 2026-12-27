/**
 * Unicode sensitive field label/attribute matcher (BD-203): covers Korean/CJK and ASCII
 * credential/PII hints on name/id/aria-label/placeholder/title/AX name while staying outside
 * rules.json so rules.json remains ASCII-byte-identical with Rust.
 */
export const SENSITIVE_FIELD_LABEL_PATTERN =
  /(?:비밀\s*번호|인증\s*번호|주민\s*(?:등록\s*)?번호|카드\s*번호|계좌\s*번호|보안\s*카드|보안\s*문자|보안\s*코드|간편\s*비밀\s*번호|결제\s*비밀\s*번호|유효\s*기간|생년\s*월일|암호|패스워드|패스코드|密码|验证码|身份证|银行卡|パスワード|暗証番号|パスコード|\b(?:pass(?:word|wd|phrase|code)?|one[-_ ]?time[-_ ]?(?:pass)?code|cvv|cvc|otp|totp|2fa|mfa|ssn|pin[-_ ]?code|verification[-_ ]?code|api[-_ ]?key|credit[-_ ]?card|card[-_ ]?num)\b)/i;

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
