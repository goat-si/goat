/**
 * The isOtherCard(el) of packages/browser-core/src/page-scripts/fill_fields.js, letter for letter: whether a field takes the
 * number or code of a gift, loyalty, rewards or discount card, a coupon, a promo code or a voucher. A test compares the two.
 */
export const OTHER_CARD_SOURCE = String.raw`  // Gift, loyalty, rewards and discount cards, coupons, promo codes and vouchers have numbers and codes too, and a
  // payment card must never land there. Every attribute is judged alone: words of two attributes never add up to one.
  var orElse = "(?: (?:and|or))+";
  var article = "(?: (?:a|an|any|e|my|the|your))* ";
  var cardPart = "(?:cards?|certificates?|codes?|num(?:bers?)?|cc|security|cvv|cvc|csc|(?:no|pan|pin)\\b)";
  var cardParts = "(?: ?" + cardPart + ")*";
  var ticket = "(?:coupon|promo(?:tion(?:al)?)?|voucher)s?";
  var otherKind = "(?:gift|loyalty|rewards?|discount|" + ticket + ")";
  var linked = "(?: ?(?:account|and|club|e|member|membership|or|points|program|programme|scheme|shop|store))*";
  var paymentCard = "(?:(?:bank|credit|debit|payment) ?card|american express|amex|discover|master ?card|visa)s?";
  // "credit or gift card" names a payment card. "store credit or gift card" does not: that credit is a balance.
  var credit = "(?:^|\\b(?:a|add|an|and|any|by|card|checkout|digits?|enter|input|major|my|new|no|number|or|pay|payment|the|use|using|valid|via|with|your) )credit";
  // between is what may stand between the word and the part of a card it belongs to.
  function rulesFor(between) {
    var otherCard = otherKind + between + " ?" + cardPart;
    var fieldEnd = "(?: ?(?:box|entry|field|input|text|value))?(?: \\d+)?$";
    var other = "(?:" + otherCard + "|" + ticket + "\\b)";
    var list = cardParts + "(?:" + orElse + " \\w+" + cardParts + ")?" + orElse + article;
    return {
      other: new RegExp(otherCard +
        // "cvv_gift", "card number on your voucher", "card number (loyalty program)"
        "|" + cardPart + "(?: (?:for|from|of|on))?(?: (?:a|an|my|the|your))? ?(?:e ?)?" + otherKind + "(?:" + linked + " ?" + otherKind + ")?" + linked + fieldEnd +
        // "voucher", "promo input 2"
        "|" + ticket + linked + fieldEnd),
      paymentToo: new RegExp("(?:(?:" + paymentCard + "|\\bdebit|" + credit + ")" + list + "(?:(?:digital|prepaid|store) )?" + other +
        "|" + other + list + paymentCard + ")(?:" + cardParts + orElse + article + other + ")*"),
    };
  }
  // A name or an id often starts with the names of the boxes around the field ("promo-banner-card-number"), so only
  // these words may stand between. In a text for people the word is about the card ("Gift/store card number"),
  // unless a payment card follows ("Rewards credit card number") or the sentence ends.
  var nameRules = rulesFor(linked);
  var textRules = rulesFor("(?: (?!(?:american|amex|bank|credit|debit|discover|master|mastercard|payment|visa)\\b)\\w+){0,3}");
  function wordsOf(text) {
    return text.slice(0, 1000).replace(/([a-z])([A-Z])/g, "$1 $2").replace(/([A-Z])([A-Z][a-z])/g, "$1 $2")
      .replace(/([A-Za-z])(\d)/g, "$1 $2").replace(/(\d)([A-Za-z])/g, "$1 $2")
      .toLowerCase().replace(/[^a-z0-9.]+/g, " ").replace(/^[ .]+|[ .]+$/g, "");
  }
  // Signs join kinds of cards too, and a dot stays as the end of a sentence.
  function textWords(text) {
    return wordsOf((text || "").slice(0, 1000).replace(/\b(?:optional|required)\b/gi, "").replace(/[\/,&|+]+/g, " or ").replace(/[.:;!?]+/g, " . "));
  }
  // "gift-card-order-card-number" is the card number of a gift card order: what stands before the page is left out.
  function nameWords(text) {
    var words = wordsOf((text || "").replace(/\./g, " "));
    var own = words.replace(/^.*(?:basket|billing|cart|checkout|order|page|purchase)s?\b/, "");
    return /\bcard|\bcc\b|\bpan\b|cvc|cvv|csc|security ?code/.test(own) ? own.trim() : words;
  }
  function isOtherCard(el) {
    var names = (el.getAttribute("autocomplete") || "").split(/\s+/).map(wordsOf).concat(nameWords(el.name), nameWords(el.id));
    var texts = [textWords(el.placeholder), textWords(el.getAttribute("aria-label"))];
    function some(test) {
      return names.some(function (words) { return test(words, nameRules); }) || texts.some(function (words) { return test(words, textRules); });
    }
    return some(function (words, rules) { return rules.other.test(words); }) && !some(function (words, rules) {
      return rules.paymentToo.test(words) && !rules.other.test(words.replace(rules.paymentToo, " "));
    });
  }
`;
