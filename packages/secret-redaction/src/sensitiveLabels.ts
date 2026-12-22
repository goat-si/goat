/**
 * Unicode sensitive field label/attribute matcher (BD-203): covers Korean/CJK and ASCII
 * credential/PII hints on name/id/aria-label/placeholder/title/AX name while staying outside
 * rules.json so rules.json remains ASCII-byte-identical with Rust.
 */
export const SENSITIVE_FIELD_LABEL_PATTERN =
  /(?:비밀\s*번호|인증\s*번호|주민\s*(?:등록\s*)?번호|카드\s*번호|계좌\s*번호|보안\s*카드|보안\s*문자|보안\s*코드|간편\s*비밀\s*번호|결제\s*비밀\s*번호|유효\s*기간|생년\s*월일|암호|패스워드|密码|验证码|身份证|银行卡|パスワード|暗証番号|パスコード|\b(?:pass(?:word|wd|phrase)?|cvv|cvc|otp|totp|2fa|mfa|ssn|pin[-_ ]?code|verification[-_ ]?code|api[-_ ]?key|credit[-_ ]?card|card[-_ ]?num)\b)/i;
