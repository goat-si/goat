import { readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const here = dirname(fileURLToPath(import.meta.url));
const SCRIPT = readFileSync(join(resolve(here, ".."), "page-scripts", "fill_fields.js"), "utf8");
const ORIGIN = "https://shop.example";
const CARD = {
  kind: "card",
  origin: ORIGIN,
  number: "4111111111111111",
  expiryMonth: "7",
  expiryYear: "2031",
  cvc: "839",
  name: "Jun Kim",
};

type Attributes = Readonly<Record<string, string>>;
/** One field per value, with that attribute alone. */
const each = (attribute: string, ...values: string[]): Attributes[] => values.map((value) => ({ [attribute]: value }));

/** Runs the shipped script over a form that holds one text input per entry and answers what each input holds then. */
function fillForm(fields: readonly Attributes[], card: object = CARD, named = false): { values: string[]; filledFields: string[] } {
  class HTMLInputElement {
    readonly tagName = "INPUT";
    readonly isConnected = true;
    readonly disabled = false;
    readonly readOnly = false;
    readonly shadowRoot = null;
    typed = "";
    readonly attributes: Attributes;
    constructor(attributes: Attributes) {
      this.attributes = attributes;
      this.typed = attributes["value"] ?? "";
    }
    get value() { return this.typed; }
    set value(next: string) { this.typed = next; }
    get id() { return this.attributes["id"] ?? ""; }
    get name() { return this.attributes["name"] ?? ""; }
    get placeholder() { return this.attributes["placeholder"] ?? ""; }
    get type() { return "text"; }
    get ownerDocument() { return page; }
    getAttribute(name: string) { return this.attributes[name] ?? null; }
    closest(selector: string) { return selector === "form" ? form : null; }
    focus() {}
    dispatchEvent() { return true; }
  }
  const inputs = fields.map((attributes) => new HTMLInputElement(attributes));
  const form = { querySelectorAll: () => inputs };
  const page = {
    activeElement: inputs[0],
    defaultView: { origin: ORIGIN, location: { origin: ORIGIN }, HTMLInputElement, Event: class {} },
  };
  const run = new Function("document", `return ${SCRIPT}`)(page) as (args: unknown, target?: unknown) => { filledFields: string[] };
  const { filledFields } = run(card, named ? inputs[0] : undefined);
  return { values: inputs.map((input) => input.value), filledFields };
}

const number = (attributes: Attributes) => fillForm([attributes]).values[0] === CARD.number;
const code = (attributes: Attributes) => fillForm([attributes]).values[0] === CARD.cvc;

describe("fill_fields.js: payment card number and security code", () => {
  it("puts what gateways left over only into a field that asks for it, also when another field is named", () => {
    const left = { kind: "card", origin: ORIGIN, name: CARD.name };
    expect(fillForm([{ name: "email" }], { ...left, rest: true }, true).values).toEqual([""]);
    expect(fillForm([{ name: "email" }, { name: "cardholder" }], { ...left, rest: true }, true).values).toEqual(["", CARD.name]);
    expect(fillForm([{ name: "holder" }], left, true).values).toEqual([CARD.name]);
  });

  it("names the parts a gateway's frame asks for without typing, and never a gift card's", () => {
    const probe = { kind: "card", origin: ORIGIN, probe: true, number: "", expiryMonth: "", expiryYear: "", cvc: "", name: "" };
    expect(fillForm([{ name: "cardnumber", value: "4" }], probe)).toEqual({ values: ["4"], filledFields: ["number"] });
    expect(fillForm([{ autocomplete: "cc-csc" }], probe).filledFields).toEqual(["cvc"]);
    expect(fillForm([{ name: "exp-date", autocomplete: "cc-exp" }], probe).filledFields).toEqual(["expMonth", "expYear"]);
    expect(fillForm([{ name: "giftCardNumber" }, { name: "email" }], probe).filledFields).toEqual([]);
  });

  it.each<Attributes>([
    ...each("name", "giftCardNumber", "gift_card_number", "payment[giftCard][cardNumber]", "payment/giftCard/cardNumber", "loyaltyCardNumber",
      "loyaltyProgramCardNumber", "rewardCardNum", "discountCardNumber", "promoCardNumber", "cardNumberGift"),
    ...each("id", "gift-card-num", "giftcardnumber", "GIFTCARDNUMBER", "eGiftCardNumber", "e-gift-card-number", "egiftcardnumber",
      "txtGiftCardNumber1", "my-rewards-card-number", "myRewardsCardNumber", "couponCardNumber", "voucher_card_number", "eVoucherCardNumber"),
    ...each("aria-label", "Gift card number", "Card number on your e-gift card", "Gift eCard number", "Loyalty card number", "Rewards card number",
      "Discount card number", "Promotional card number"),
    { placeholder: "Enter your 16-digit gift card number" },
    { name: "card_number", "aria-label": "Voucher" },
    { name: "cardnumber", placeholder: "Coupon code" },
    { name: "cardnumber", placeholder: "Enter your voucher:" },
    { name: "cardnumber", id: "promoInput" },
    // The page's own hint does not outweigh what the field says it is for.
    { autocomplete: "cc-number", name: "giftCardNumber" },
    { autocomplete: "cc-number", "aria-label": "Gift card number" },
    { autocomplete: "section-giftcard cc-number" },
    { autocomplete: "cc-number", id: "voucher" },
    // A credit that is a balance is no payment card, and neither is a card that is only ruled out.
    ...each("aria-label", "Store credit or gift card number", "Gift card or store credit card number", "Gift card number, not credit card",
      "Coupon or gift card number", "Loyalty program member card number", "Gift card or credit voucher card number", "Gift/Store Card Number",
      "Gift or store card number", "Gift voucher/card number", "Loyalty/membership card number", "Loyalty points card number",
      "Loyalty scheme card number", "Rewards/Member card number", "Card number (loyalty program)", "Card number (loyalty program, optional)",
      "Card number (loyalty program) required", "Card number (loyalty/rewards)", "Card number on your voucher (required)"),
    ...each("name", "creditGiftCardNumber", "card_num_gift", "checkout[gift_cards][0][card_number]", "giftCards.0.cardNumber",
      "giftVoucherOrCardNumber", "giftOrStoreCardNumber", "loyaltyPointsCardNumber"),
    ...each("id", "order-gift-card-number", "gift-pan", "cardNumberGiftInput", "credit-or-gift-cards-gift-card-number"),
    { placeholder: "Loyalty PAN" },
    // The same for the security code.
    ...each("name", "giftCardCvv", "cvv_gift", "cvv_gift_1", "rewardsCardSecurityCode", "voucherSecurityCode", "couponCvc"),
    ...each("id", "gift-card-security-code", "giftcardcvc", "eGiftCardSecurityCode", "loyalty-card-csc", "promo-security-code", "discountCardCvv"),
    ...each("aria-label", "Gift/store card security code", "Rewards points card security code", "Security code on the back of your gift card"),
    { autocomplete: "cc-csc", name: "giftCardPin" },
    { autocomplete: "cc-csc", placeholder: "Voucher PIN" },
  ])("never puts the card number or the security code into %j", (attributes) => {
    for (const named of [false, true]) expect(fillForm([attributes], CARD, named)).toEqual({ values: [""], filledFields: [] });
  });

  it.each<Attributes>([
    ...each("aria-label", "Credit or gift card number", "Credit, debit or gift card number", "Credit/Debit/Gift Card Number",
      "Enter credit or gift card number", "Card number (credit or gift card)", "Credit card & gift card number", "Visa or gift card number",
      "Payment card or voucher card number", "Credit card number, gift card or voucher number", "Visa, Mastercard or gift card number",
      "Credit/Debit/Prepaid gift card number", "Gift/store card or credit card number", "Rewards or credit card number",
      "Major credit or gift card number", "Credit, debit, or gift card number (required)"),
    ...each("placeholder", "Gift card or credit card number", "Gift card number or credit card number"),
    ...each("id", "creditOrGiftCardNumber", "gift-card-or-credit-card-number"),
    { name: "giftCardNumber", "aria-label": "Credit or gift card number" },
    { autocomplete: "cc-number", "aria-label": "Credit or gift card" },
    { id: "gift-order-1842-card-number", name: "giftCardNumber", "aria-label": "Credit or gift card number" },
    // Fields that ask for a payment card alone.
    { autocomplete: "cc-number" },
    ...each("name", "cardnumber", "cardNumber"),
    ...each("aria-label", "Card number", "Rewards credit card number", "Earn rewards. Enter your card number"),
    { id: "order-gift-2231", "aria-label": "Card number" },
    { id: "gift-order-1842-card-number", name: "cardnumber" },
    { id: "gift-card-order-card-number", autocomplete: "cc-number" },
    ...each("id", "cc-num", "giftCardCheckout.cardNumber", "promo-banner-card-number", "coupon-page-card-number", "voucher-form-wrapper-card-number"),
    { id: "voucher-order-77", autocomplete: "cc-number" },
    { name: "gift", id: "card-number" },
    { autocomplete: "section-gift billing cc-number" },
    { "aria-label": "Card number", placeholder: "Earn rewards with every order" },
  ])("fills the card number where a payment card is asked for, alone or as the alternative: %j", (attributes) => {
    expect(number(attributes)).toBe(true);
  });

  it.each<Attributes>([
    { autocomplete: "cc-csc" },
    { name: "cvv" },
    ...each("aria-label", "Security code", "Credit or gift card security code"),
    ...each("id", "gift-card-order-cvv", "promo-order-security-code"),
  ])("still fills the security code into %j", (attributes) => {
    expect(code(attributes)).toBe(true);
  });

  it("leaves the gift card fields of a checkout alone and fills the payment ones after them", () => {
    const store = fillForm([
      { name: "number1", "aria-label": "Gift/Store Card Number" },
      { name: "cardNumber" },
      { name: "cvv1", "aria-label": "Gift/Store Card Security Code" },
      { name: "cvv" },
    ]);
    expect(store.values).toEqual(["", CARD.number, "", CARD.cvc]);
    // The field a person names wins over another one the page marks as the card number.
    expect(fillForm([{ name: "cardNumber" }, { autocomplete: "cc-number" }], CARD, true).values).toEqual([CARD.number, ""]);
    // The number alone goes into no field that does not ask for it, also when that field is named.
    expect(fillForm([{ name: "gift" }], { kind: "card", origin: ORIGIN, number: CARD.number }, true).values).toEqual([""]);
  });

  it("stays fast on attributes made to be slow", () => {
    const started = performance.now();
    for (const part of ["/", " ", " /", "gift ", "gift card or ", "credit card or ", "promo a b "]) {
      const text = `gift card num visa${part.repeat(200_000 / part.length)}x`;
      fillForm([{ id: text, name: text, placeholder: text, "aria-label": text }]);
    }
    expect(performance.now() - started).toBeLessThan(2_000);
  });
});
