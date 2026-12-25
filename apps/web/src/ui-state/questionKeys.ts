// The keys of a question with options, the same in the chat's question panel and in both Inbox cards. A number chooses an
// option and never sends. Enter does what the card's visible button does, and only for an option the person chose here:
// one that came preselected or is only recommended does not count until they click it or press its number or Enter on it.
import { hasBlockingShortcutOverlay } from "../keybindingsStore";
import { isEditableFocused } from "../lib/editableFocus";
import { isImeComposingEvent } from "./ime.ts";

const OPTION = "[data-question-option], [data-inbox-option]";
const CARDS = ["data-question-card", "data-inbox-question-card", "data-inbox-decision-card"];
/** Enter belongs to whatever is focused here. */
const HAS_ITS_OWN_KEYS =
  'a[href], button, input, select, textarea, summary, [contenteditable]:not([contenteditable="false"]), [tabindex]:not([tabindex="-1"])';
const OVERLAY = '[role="dialog"], [role="alertdialog"], [aria-modal="true"], [role="menu"], [role="combobox"], [data-slot$="popup"]';

/** The option buttons the person chose, each with the card it was chosen in. */
const chosen = new WeakMap<Element, string>();
if (typeof document !== "undefined") {
  document.addEventListener("click", (event) => {
    const option = event.target instanceof Element ? event.target.closest(OPTION) : null;
    const card = option?.closest(CARDS.map((name) => "[" + name + "]").join(", "));
    const cardId = card ? CARDS.map((name) => card.getAttribute(name)).find((id) => id !== null) : undefined;
    if (option && cardId) chosen.set(option, cardId);
  }, true);
}

/**
 * What a key does for this card (the value of its card attribute): the index of the option it chooses, "send" for the
 * visible button, or null when the key is not the card's. A card beside the chat in front (besideChat) takes only Enter
 * on its own chosen option. The caller still checks that the option exists and that its button is enabled.
 */
export function questionKey(event: KeyboardEvent, cardId: string, multiSelect: boolean, besideChat = false): number | "send" | null {
  if (event.defaultPrevented || event.repeat || event.metaKey || event.ctrlKey || event.altKey || event.shiftKey) return null;
  if (isImeComposingEvent(event) || hasBlockingShortcutOverlay()) return null;
  const card = questionCard(cardId);
  const target = event.target instanceof Element ? event.target : null;
  if (card === null || target?.closest(OVERLAY)) return null;
  const options = [...card.querySelectorAll(OPTION)];
  const focusedOption = target?.closest(OPTION) ?? null;

  if (event.key === "Enter") {
    if (multiSelect) return null;
    const selected = options.find((option) => option.getAttribute("aria-pressed") === "true" || option.getAttribute("aria-checked") === "true");
    if (selected === undefined || chosen.get(selected) !== cardId) return null;
    if (focusedOption !== null) return focusedOption === selected ? "send" : null;
    return besideChat || target?.closest(HAS_ITS_OWN_KEYS) ? null : "send";
  }

  if (besideChat || !/^[1-9]$/.test(event.key)) return null;
  if (isEditableFocused(event.target)) return null;
  const index = Number(event.key) - 1;
  const option = options[index];
  if (option === undefined) return null;
  chosen.set(option, cardId);
  return index;
}

/** Presses the visible button of an Inbox card; a disabled one does nothing. */
export function pressInboxSubmit(cardId: string): void {
  questionCard(cardId)?.querySelector<HTMLButtonElement>("[data-inbox-submit]")?.click();
}

function questionCard(cardId: string): Element | null {
  const id = CSS.escape(cardId);
  return document.querySelector(CARDS.map((name) => "[" + name + '="' + id + '"]').join(", "));
}
