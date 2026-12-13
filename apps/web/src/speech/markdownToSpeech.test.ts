import { describe, expect, it } from "vitest";
import {
  detectSpeechLocale,
  markdownToSpokenText,
  selectSpeechVoice,
  splitSpeechChunks,
} from "./markdownToSpeech.ts";

describe("markdownToSpokenText", () => {
  it("strips Markdown headings, emphasis, links, inline code, lists, and blockquotes into natural prose", () => {
    const input = [
      "## Summary",
      "",
      "Check **deployment** in `apps/web` and see [the docs](https://example.com/a/b?q=1).",
      "",
      "> Keep the *surface* calm and ~~loud~~ neutral.",
      "",
      "- [x] First task",
      "- Second task with ![diagram](https://example.com/img.png)",
      "---",
      "<!-- hidden comment -->",
      "Done.",
    ].join("\n");

    const spoken = markdownToSpokenText(input);
    expect(spoken).toContain("Summary");
    expect(spoken).toContain("Check deployment in apps/web and see the docs.");
    expect(spoken).toContain("Keep the surface calm and loud neutral.");
    expect(spoken).toContain("First task");
    expect(spoken).toContain("Second task with diagram");
    expect(spoken).toContain("Done.");
    expect(spoken).not.toContain("##");
    expect(spoken).not.toContain("**");
    expect(spoken).not.toContain("https://example.com");
    expect(spoken).not.toContain("hidden comment");
    expect(spoken).not.toContain("```");
  });

  it("replaces fenced code blocks with concise summaries instead of raw punctuation", () => {
    const input = [
      "Here is the fix:",
      "```typescript",
      "export function add(a: number, b: number): number { return a + b; }",
      "```",
      "And a shell snippet:",
      "~~~",
      "echo 'hello'",
      "~~~",
    ].join("\n");

    const spoken = markdownToSpokenText(input, {
      codeBlockSummary: (lang) =>
        lang ? `Code block in ${lang} omitted.` : "Code block omitted.",
    });

    expect(spoken).toContain("Here is the fix:");
    expect(spoken).toContain("Code block in typescript omitted.");
    expect(spoken).toContain("And a shell snippet:");
    expect(spoken).toContain("Code block omitted.");
    expect(spoken).not.toContain("return a + b");
    expect(spoken).not.toContain("echo");
  });

  it("handles unclosed code fences cleanly without leaking raw code", () => {
    const input = "Intro text.\n```rust\nfn main() { println!(\"hi\"); }";
    const spoken = markdownToSpokenText(input, {
      codeBlockSummary: (lang) => (lang ? `${lang} code.` : "Code."),
    });
    expect(spoken).toBe("Intro text. rust code.");
  });

  it("normalizes markdown tables without reading separator pipes", () => {
    const input = [
      "| Name | Status |",
      "| --- | :---: |",
      "| Claude | Ready |",
      "| Codex | Missing |",
    ].join("\n");

    const spoken = markdownToSpokenText(input);
    expect(spoken).toContain("Name, Status");
    expect(spoken).toContain("Claude, Ready");
    expect(spoken).toContain("Codex, Missing");
    expect(spoken).not.toContain("|");
    expect(spoken).not.toContain("---");
  });

  it("preserves inline triple-backtick code without swallowing following lines (CommonMark §4.5)", () => {
    const input = "```inline code```\nImportant second line that must be spoken.";
    const spoken = markdownToSpokenText(input);
    expect(spoken).toContain("inline code");
    expect(spoken).toContain("Important second line that must be spoken.");
  });

  it("preserves generic/JSX identifiers inside inline code and keeps currency ranges intact", () => {
    const input = "Use `Array<string>` and `<ReadAloudButton />` for $10 to $20, while $x + y$ is math.";
    const spoken = markdownToSpokenText(input);
    expect(spoken).toContain("Array<string>");
    expect(spoken).toContain("<ReadAloudButton />");
    expect(spoken).toContain("$10 to $20");
    expect(spoken).toContain("x + y");
  });

  it("returns empty string for whitespace or HTML-comment-only input", () => {
    expect(markdownToSpokenText("   \n<!-- only comment -->\n---")).toBe("");
  });
});

describe("splitSpeechChunks", () => {
  it("splits long English prose on sentence boundaries within max length", () => {
    const text =
      "First sentence is clear and concise. Second sentence explains the layout update in detail. Third sentence confirms all checks pass without regressions.";
    const chunks = splitSpeechChunks(text, 80);
    expect(chunks.length).toBeGreaterThanOrEqual(2);
    for (const chunk of chunks) {
      expect(chunk.length).toBeLessThanOrEqual(80);
      expect(chunk.trim().length).toBeGreaterThan(0);
    }
    expect(chunks.join(" ")).toBe(text);
  });

  it("preserves all text across mid-sentence dots (versions, filenames, decimals) in long strings", () => {
    const text = "Version 2.1.10 checks apps/web/src/foo.ts and config.json at 3.14ms. ".repeat(6).trim();
    const chunks = splitSpeechChunks(text, 120);
    expect(chunks.length).toBeGreaterThanOrEqual(3);
    expect(chunks.join(" ")).toBe(text);
    expect(chunks.join(" ")).toContain("Version 2.1.10");
    expect(chunks.join(" ")).toContain("config.json");
  });

  it("uses tighter CJK sentence/clause chunking and preserves emoji surrogate pairs", () => {
    const text =
      "첫 번째 문장은 음성 합성을 테스트합니다。두 번째 문장도 한국어와 일본어 문장 부호를 확인합니다！세 번째 문장에는 이모지가 포함됩니다 🎉🚀 그리고 길게 이어지는 문장이 안전하게 분할되는지 확인합니다。";
    const chunks = splitSpeechChunks(text);
    expect(chunks.length).toBeGreaterThanOrEqual(2);
    for (const chunk of chunks) {
      expect(chunk.length).toBeLessThanOrEqual(110);
      // No lone UTF-16 surrogates from naive .slice()
      expect(/[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/.test(chunk)).toBe(false);
    }
  });
});

describe("detectSpeechLocale & selectSpeechVoice", () => {
  it("detects Korean, Japanese, Chinese, and Cyrillic scripts and falls back to UI locale", () => {
    expect(detectSpeechLocale("안녕하세요, GOAT입니다.", "en")).toBe("ko-KR");
    expect(detectSpeechLocale("こんにちは、テストです。", "en")).toBe("ja-JP");
    expect(detectSpeechLocale("你好，这是一个测试。", "en")).toBe("zh-CN");
    expect(detectSpeechLocale("完了しました。", "ja")).toBe("ja-JP");
    expect(detectSpeechLocale("設定完了", "ja")).toBe("ja-JP");
    expect(detectSpeechLocale("Привет, это тест.", "en")).toBe("ru-RU");
    expect(detectSpeechLocale("Hello world", "fr")).toBe("fr-FR");
    expect(detectSpeechLocale("Hello world", "pt-BR")).toBe("pt-BR");
  });

  it("prefers exact BCP-47 localService voice, then language prefix match, else null", () => {
    const voice = (name: string, lang: string, localService: boolean, isDefault = false) =>
      ({ name, lang, localService, default: isDefault, voiceURI: name }) as SpeechSynthesisVoice;

    const voices = [
      voice("Remote KO", "ko-KR", false, true),
      voice("Local KO", "ko-KR", true, false),
      voice("Local EN-GB", "en-GB", true, false),
      voice("Local EN-US", "en-US", true, true),
    ];

    expect(selectSpeechVoice(voices, "ko-KR")?.name).toBe("Local KO");
    expect(selectSpeechVoice(voices, "en-AU")?.name).toBe("Local EN-US");
    expect(selectSpeechVoice(voices, "ja-JP")).toBeNull();
  });
});
