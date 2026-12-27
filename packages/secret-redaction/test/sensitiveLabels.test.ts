import { describe, expect, it } from "vitest";
import { isSensitiveField, isSensitiveFieldLabel } from "../src/index.ts";

describe("P0 #2 (BD-203): Unicode Korean/CJK sensitive field matcher", () => {
  it("detects Korean, CJK, and ASCII sensitive field hints across name, id, ariaLabel, placeholder, title, and label", () => {
    const sensitiveHints = [
      "비밀번호",
      "비밀 번호",
      "인증번호",
      "주민등록번호",
      "주민 번호",
      "카드번호",
      "계좌번호",
      "보안카드",
      "암호",
      "패스워드",
      "패스코드",
      "Passcode",
      "One-time code",
      "one time passcode",
      "cvv",
      "CVC",
      "otp",
      "密码",
      "パスワード",
    ];
    for (const hint of sensitiveHints) {
      expect(isSensitiveFieldLabel(hint), `isSensitiveFieldLabel(${hint})`).toBe(true);
      expect(isSensitiveField({ type: "text", placeholder: hint }), `placeholder=${hint}`).toBe(true);
      expect(isSensitiveField({ type: "text", ariaLabel: hint }), `ariaLabel=${hint}`).toBe(true);
      expect(isSensitiveField({ type: "text", title: hint }), `title=${hint}`).toBe(true);
      expect(isSensitiveField({ type: "text", label: hint }), `label=${hint}`).toBe(true);
    }
  });

  it("knows a one-time code by its autocomplete, name or id in any spelling", () => {
    for (const name of ["oneTimeCode", "one_time_code", "one-time-code", "loginOneTimeCode", "oneTimePasscode"]) {
      expect(isSensitiveField({ type: "text", name }), name).toBe(true);
      expect(isSensitiveField({ type: "tel", id: name }), name).toBe(true);
    }
    expect(isSensitiveField({ type: "text", autocomplete: "one-time-code" })).toBe(true);
    for (const name of ["timeCode", "oneTimeOffer", "zoneTime", "postcode"]) expect(isSensitiveField({ type: "text", name }), name).toBe(false);
  });

  it("excludes checkbox, radio, and button types even when their label mentions a sensitive term", () => {
    for (const type of ["checkbox", "radio", "button", "submit", "reset", "file"]) {
      expect(
        isSensitiveField({ type, name: "비밀번호", ariaLabel: "비밀번호 표시", placeholder: "비밀번호" }),
        `excluded type=${type}`,
      ).toBe(false);
    }
  });

  it("does not take an instruction not to write a secret for a secret field, while the field is empty", () => {
    const warnings = ["현관 비밀번호는 여기 적지 마세요", "비밀번호를 입력하지 마세요", "카드번호는 메모에 남기지 말아 주세요", "패스코드는 여기 적지 마세요", "Do not write your password here", "Please don\u2019t type your password in the comments"];
    for (const placeholder of warnings) {
      expect(isSensitiveField({ type: "text", placeholder, value: "" }), placeholder).toBe(false);
      expect(isSensitiveField({ type: "textarea", label: placeholder, value: "" }), placeholder).toBe(false);
      // A person can write the secret there all the same, and a caller that does not know the value may not guess.
      expect(isSensitiveField({ type: "text", placeholder, value: "1234*" }), placeholder + " (filled)").toBe(true);
      expect(isSensitiveField({ type: "text", placeholder }), placeholder + " (unknown)").toBe(true);
      expect(isSensitiveField({ type: "password", placeholder, value: "" }), placeholder + " (password)").toBe(true);
      expect(isSensitiveField({ type: "text", name: "password", placeholder, value: "" }), placeholder + " (name)").toBe(true);
      expect(isSensitiveField({ type: "text", label: "비밀번호", placeholder, value: "" }), placeholder + " (label)").toBe(true);
      expect(isSensitiveField({ type: "text", autocomplete: "one-time-code", placeholder, value: "" }), placeholder + " (code)").toBe(true);
    }
  });

  it("keeps a secret field whose hint only forbids something else", () => {
    for (const placeholder of ["비밀번호 (공백은 입력하지 마세요)", "비밀번호를 타인에게 알려주지 마세요", "비밀번호는 생일로 입력하지 마세요", "Password (do not enter spaces)", "Never share your password", "Do not enter your password twice", "비밀번호는 여기 적지 마세요. 인증번호"])
      expect(isSensitiveField({ type: "text", placeholder, value: "" }), placeholder).toBe(true);
  });

  it("does not flag ordinary Korean or English non-sensitive fields", () => {
    for (const benign of ["이름", "이메일", "검색어", "닉네임", "배송지 주소", "search", "opinion"]) {
      expect(isSensitiveFieldLabel(benign), `benign=${benign}`).toBe(false);
      expect(isSensitiveField({ type: "text", placeholder: benign, label: benign }), `field=${benign}`).toBe(false);
    }
  });
});
