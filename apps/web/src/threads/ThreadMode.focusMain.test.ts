// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";
import { queryMainComposerInput } from "./ThreadMode.tsx";

afterEach(() => {
  document.body.innerHTML = "";
});

describe("ThreadMode Shift+Esc focus-main selector across non-English locales (P1-2)", () => {
  const nonEnglishAriaLabels = [
    ["ko", "메시지"],
    ["ja", "メッセージ"],
    ["zh", "消息"],
    ["de", "Nachricht"],
    ["es", "Mensaje"],
    ["pt-BR", "Mensagem"],
    ["ru", "Сообщение"],
  ] as const;

  for (const [locale, ariaLabel] of nonEnglishAriaLabels) {
    it(`finds the main composer inside [data-chat-column] in ${locale} (${ariaLabel}) and never picks side-chat`, () => {
      document.body.innerHTML = `
        <div data-chat-column="">
          <div aria-label="Agent detail">
            <div data-goat2-composer-editor="true" role="textbox" aria-label="Message Agent" tabindex="0"></div>
          </div>
          <div data-chat-composer-area="">
            <div data-goat2-composer-editor="true" role="textbox" aria-label="${ariaLabel}" tabindex="0"></div>
          </div>
        </div>
        <div data-side-chat-surface="side-1">
          <div data-goat2-composer-editor="true" role="textbox" aria-label="${ariaLabel}" tabindex="0"></div>
        </div>
      `;

      const expected = document.querySelector<HTMLElement>(
        '[data-chat-column] [data-chat-composer-area] [data-goat2-composer-editor="true"]',
      );
      expect(expected).not.toBeNull();
      expect(queryMainComposerInput()).toBe(expected);
    });
  }

  it("never returns a side-chat composer even when nested or alone", () => {
    document.body.innerHTML = `
      <div data-chat-column="">
        <div data-side-chat-surface="side-1">
          <div data-goat2-composer-editor="true" role="textbox" aria-label="메시지" tabindex="0"></div>
        </div>
      </div>
    `;
    expect(queryMainComposerInput()).toBeNull();
  });
});
