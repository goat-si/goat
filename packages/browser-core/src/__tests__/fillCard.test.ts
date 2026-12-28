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

/** Runs the shipped script over a form that holds one text input per entry and answers what each input holds then. */
function fillForm(fields: readonly Attributes[]): { values: string[]; filledFields: string[] } {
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
  const run = new Function("document", `return ${SCRIPT}`)(page) as (args: unknown) => { filledFields: string[] };
  const { filledFields } = run(CARD);
  return { values: inputs.map((input) => input.value), filledFields };
}

const number = (attributes: Attributes) => fillForm([attributes]).values[0] === CARD.number;
const code = (attributes: Attributes) => fillForm([attributes]).values[0] === CARD.cvc;

describe("fill_fields.js: payment card number and security code", () => {
  it.each<Attributes>([
    { name: "giftCardNumber" },
    { name: "gift_card_number" },
    { id: "gift-card-num" },
    { id: "giftcardnumber" },
    { id: "GIFTCARDNUMBER" },
    { id: "eGiftCardNumber" },
    { id: "e-gift-card-number" },
    { id: "egiftcardnumber" },
    { id: "txtGiftCardNumber1" },
    { name: "payment[giftCard][cardNumber]" },
    { name: "payment/giftCard/cardNumber" },
    { "aria-label": "Gift card number" },
    { "aria-label": "Card number on your e-gift card" },
    { placeholder: "Enter your 16-digit gift card number" },
    { "aria-label": "Gift eCard number" },
    { name: "loyaltyCardNumber" },
    { name: "loyaltyProgramCardNumber" },
    { "aria-label": "Loyalty card number" },
    { id: "my-rewards-card-number" },
    { id: "myRewardsCardNumber" },
    { "aria-label": "Rewards card number" },
    { name: "rewardCardNum" },
    { name: "discountCardNumber" },
    { "aria-label": "Discount card number" },
    { id: "couponCardNumber" },
    { name: "promoCardNumber" },
    { "aria-label": "Promotional card number" },
    { id: "voucher_card_number" },
    { id: "eVoucherCardNumber" },
    { name: "cardNumberGift" },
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
    { "aria-label": "Store credit or gift card number" },
    { "aria-label": "Gift card or store credit card number" },
    { "aria-label": "Gift card number, not credit card" },
    { name: "creditGiftCardNumber" },
    { "aria-label": "Coupon or gift card number" },
    { id: "order-gift-card-number" },
    { id: "gift-pan" },
    { placeholder: "Loyalty PAN" },
    { name: "card_num_gift" },
    { name: "checkout[gift_cards][0][card_number]" },
    { name: "giftCards.0.cardNumber" },
    { id: "cardNumberGiftInput" },
    { "aria-label": "Loyalty program member card number" },
    { id: "credit-or-gift-cards-gift-card-number" },
    { "aria-label": "Gift card or credit voucher card number" },
    { "aria-label": "Gift/Store Card Number" },
    { "aria-label": "Gift or store card number" },
    { "aria-label": "Gift voucher/card number" },
    { "aria-label": "Loyalty/membership card number" },
    { "aria-label": "Loyalty points card number" },
    { "aria-label": "Loyalty scheme card number" },
    { "aria-label": "Rewards/Member card number" },
    { "aria-label": "Card number (loyalty program)" },
    { "aria-label": "Card number (loyalty program, optional)" },
    { "aria-label": "Card number (loyalty program) required" },
    { "aria-label": "Card number (loyalty/rewards)" },
    { "aria-label": "Card number on your voucher (required)" },
    { name: "giftVoucherOrCardNumber" },
    { name: "giftOrStoreCardNumber" },
    { name: "loyaltyPointsCardNumber" },
  ])("never puts the card number into %j", (attributes) => {
    expect(fillForm([attributes])).toEqual({ values: [""], filledFields: [] });
  });

  it.each<Attributes>([
    { name: "giftCardCvv" },
    { id: "gift-card-security-code" },
    { id: "giftcardcvc" },
    { name: "cvv_gift" },
    { name: "cvv_gift_1" },
    { "aria-label": "Gift/store card security code" },
    { "aria-label": "Rewards points card security code" },
    { "aria-label": "Security code on the back of your gift card" },
    { id: "eGiftCardSecurityCode" },
    { id: "loyalty-card-csc" },
    { name: "rewardsCardSecurityCode" },
    { name: "voucherSecurityCode" },
    { name: "couponCvc" },
    { id: "promo-security-code" },
    { id: "discountCardCvv" },
    { autocomplete: "cc-csc", name: "giftCardPin" },
    { autocomplete: "cc-csc", placeholder: "Voucher PIN" },
  ])("never puts the security code into %j", (attributes) => {
    expect(fillForm([attributes])).toEqual({ values: [""], filledFields: [] });
  });

  it.each<Attributes>([
    { "aria-label": "Credit or gift card number" },
    { "aria-label": "Credit, debit or gift card number" },
    { "aria-label": "Credit/Debit/Gift Card Number" },
    { "aria-label": "Enter credit or gift card number" },
    { "aria-label": "Card number (credit or gift card)" },
    { placeholder: "Gift card or credit card number" },
    { placeholder: "Gift card number or credit card number" },
    { "aria-label": "Credit card & gift card number" },
    { "aria-label": "Visa or gift card number" },
    { "aria-label": "Payment card or voucher card number" },
    { "aria-label": "Credit card number, gift card or voucher number" },
    { "aria-label": "Visa, Mastercard or gift card number" },
    { "aria-label": "Credit/Debit/Prepaid gift card number" },
    { "aria-label": "Gift/store card or credit card number" },
    { "aria-label": "Rewards or credit card number" },
    { "aria-label": "Major credit or gift card number" },
    { "aria-label": "Credit, debit, or gift card number (required)" },
    { id: "creditOrGiftCardNumber" },
    { id: "gift-card-or-credit-card-number" },
    { name: "giftCardNumber", "aria-label": "Credit or gift card number" },
    { autocomplete: "cc-number", "aria-label": "Credit or gift card" },
  ])("fills the card number where a payment card is named as the alternative: %j", (attributes) => {
    expect(number(attributes)).toBe(true);
  });

  it.each<Attributes>([
    { autocomplete: "cc-number" },
    { name: "cardnumber" },
    { name: "cardNumber" },
    { id: "cc-num" },
    { "aria-label": "Card number" },
    { "aria-label": "Rewards credit card number" },
    { id: "order-gift-2231", "aria-label": "Card number" },
    { id: "gift-order-1842-card-number", name: "cardnumber" },
    { id: "gift-card-order-card-number", autocomplete: "cc-number" },
    { id: "giftCardCheckout.cardNumber" },
    { id: "promo-banner-card-number" },
    { id: "voucher-order-77", autocomplete: "cc-number" },
    { id: "coupon-page-card-number" },
    { name: "gift", id: "card-number" },
    { autocomplete: "section-gift billing cc-number" },
    { "aria-label": "Card number", placeholder: "Earn rewards with every order" },
    { "aria-label": "Earn rewards. Enter your card number" },
    { id: "voucher-form-wrapper-card-number" },
  ])("still fills the card number into %j", (attributes) => {
    expect(number(attributes)).toBe(true);
  });

  it.each<Attributes>([
    { autocomplete: "cc-csc" },
    { name: "cvv" },
    { "aria-label": "Security code" },
    { id: "gift-card-order-cvv" },
    { id: "promo-order-security-code" },
    { "aria-label": "Credit or gift card security code" },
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
    const checkout = fillForm([
      { name: "giftCardNumber" },
      { name: "giftCardSecurityCode" },
      { name: "promoCode" },
      { name: "cardNumber" },
      { name: "expiry", placeholder: "MM / YY" },
      { name: "securityCode" },
      { name: "cardholder" },
    ]);
    expect(checkout.values).toEqual(["", "", "", CARD.number, "07/31", CARD.cvc, CARD.name]);
    expect(checkout.filledFields).toEqual(["number", "expMonth", "expYear", "cvc", "name"]);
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
