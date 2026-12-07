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

  it("excludes checkbox, radio, and button types even when their label mentions a sensitive term", () => {
    for (const type of ["checkbox", "radio", "button", "submit", "reset", "file"]) {
      expect(
        isSensitiveField({ type, name: "비밀번호", ariaLabel: "비밀번호 표시", placeholder: "비밀번호" }),
        `excluded type=${type}`,
      ).toBe(false);
    }
  });

  it("does not flag ordinary Korean or English non-sensitive fields", () => {
    for (const benign of ["이름", "이메일", "검색어", "닉네임", "배송지 주소", "search", "opinion"]) {
      expect(isSensitiveFieldLabel(benign), `benign=${benign}`).toBe(false);
      expect(isSensitiveField({ type: "text", placeholder: benign, label: benign }), `field=${benign}`).toBe(false);
    }
  });
});
