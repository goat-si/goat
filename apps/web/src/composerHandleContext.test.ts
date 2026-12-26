// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { createMainComposerHandle } from "./composerHandleContext.ts";

afterEach(() => {
  document.body.innerHTML = "";
});

describe("composerHandleContext — locale-independent main composer targeting (P1-2)", () => {
  const localizedLabels = [
    ["ko", "메시지"],
    ["ja", "メッセージ"],
    ["zh", "消息"],
    ["de", "Nachricht"],
    ["es", "Mensaje"],
    ["pt-BR", "Mensagem"],
    ["ru", "Сообщение"],
  ] as const;

  for (const [locale, ariaLabel] of localizedLabels) {
    it(`focuses and reads the main composer (not side-chat) in ${locale} locale (${ariaLabel})`, () => {
      document.body.innerHTML = `
        <div data-side-chat-surface="side-1">
          <div data-goat2-composer-editor="true" role="textbox" aria-label="${ariaLabel}" tabindex="0">Side draft</div>
        </div>
        <div data-chat-column="">
          <div data-chat-composer-area="">
            <div data-goat2-composer-editor="true" role="textbox" aria-label="${ariaLabel}" tabindex="0">Main draft</div>
          </div>
        </div>
      `;

      const sideEditor = document.querySelector<HTMLElement>('[data-side-chat-surface] [data-goat2-composer-editor="true"]')!;
      const mainEditor = document.querySelector<HTMLElement>('[data-chat-column] [data-goat2-composer-editor="true"]')!;
      sideEditor.focus();
      expect(document.activeElement).toBe(sideEditor);

      const quoted: unknown[] = [];
      const handle = createMainComposerHandle({
        blocked: null,
        send: vi.fn().mockResolvedValue(true),
        insert: () => {},
        quote: (quote) => quoted.push(quote) > 0,
      });

      handle.focusAtEnd();
      expect(document.activeElement).toBe(mainEditor);

      // A reply goes to the composer as a quote of its own: the draft text stays as typed.
      expect(handle.replyToResponse({ excerpt: "Assistant quote", messageId: "m-1" })).toBe(true);
      expect(quoted).toEqual([{ excerpt: "Assistant quote", messageId: "m-1" }]);
      expect(mainEditor.textContent).toBe("Main draft");
    });
  }
});
