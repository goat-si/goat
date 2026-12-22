// The sensitive-field check as page source, built from the same rules as isSensitiveField (index.ts) so scripts that
// run inside a page refuse the same fields. It answers with booleans only and never returns a field's value.
import rules from "../rules.json" with { type: "json" };
import { SENSITIVE_FIELD_LABEL_PATTERN } from "./sensitiveLabels.ts";

/**
 * Attribute words the page checks refused before they shared this source; matched after splitting camelCase and _ or -.
 * "pass" and "ssn" count when no other word continues them (dbpass, pass1, userssn), so passenger and classname do not.
 */
const EXTRA_FIELD_WORDS =
  "pass(?![a-z])|pass(?:w|code|key|phrase|port)|ssn(?![a-z])|ssnum|(?:^|[^a-z0-9])pin(?:$|[^a-z0-9])|otp|totp|2fa|mfa|cvc|cvv|csc|security.?code|card.?num|cc.?num|\\bpan\\b|secret|token";

/** More descendants than this are not inspected one by one: the element counts as holding a sensitive field. */
const MAX_INSPECTED_DESCENDANTS = 5_000;

/**
 * Function declarations to place inside a page function body:
 * goatMaskedByCss(el): the element's text is drawn as dots by -webkit-text-security (an inherited property).
 * goatSensitiveField(el): the element is, or is labelled as, a credential, card or identity field. Checkbox, radio,
 * button and similar input types never are. Unreadable styles count as masked.
 * goatHoldsSensitiveField(el): the element or a light-DOM descendant is one.
 */
export const SENSITIVE_FIELD_PAGE_SOURCE = `
  var goatExcludedTypes = ${JSON.stringify(rules.fields.excludedTypes)};
  var goatSecretTypes = ${JSON.stringify(rules.fields.types)};
  var goatSecretAutocomplete = ${JSON.stringify(rules.fields.autocomplete)};
  var goatSecretNameRe = new RegExp(${JSON.stringify(rules.secretName.pattern)}, ${JSON.stringify(rules.secretName.flags)});
  var goatSecretLabelRe = new RegExp(${JSON.stringify(SENSITIVE_FIELD_LABEL_PATTERN.source)}, ${JSON.stringify(SENSITIVE_FIELD_LABEL_PATTERN.flags)});
  var goatExtraWordsRe = new RegExp(${JSON.stringify(EXTRA_FIELD_WORDS)}, "i");
  function goatAttr(el, name) {
    return typeof el.getAttribute === "function" ? String(el.getAttribute(name) || "") : "";
  }
  function goatText(value, fallback) {
    return typeof value === "string" && value ? value : fallback;
  }
  function goatIsFormField(el) {
    var tag = String(el.tagName || "").toUpperCase();
    if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT" || el.isContentEditable === true) return true;
    return /^(?:textbox|searchbox|combobox|spinbutton)$/i.test(goatAttr(el, "role").trim());
  }
  function goatMaskedByCss(el) {
    var win = el.ownerDocument && el.ownerDocument.defaultView;
    if (!win || typeof win.getComputedStyle !== "function") return false;
    try {
      var security = String(win.getComputedStyle(el).getPropertyValue("-webkit-text-security") || "").trim().toLowerCase();
      return security !== "" && security !== "none";
    } catch (e) {
      return true;
    }
  }
  function goatLabelTexts(el) {
    var out = [];
    var labels = el.labels;
    for (var i = 0; labels && i < labels.length && i < 8; i += 1) out.push(String(labels[i].textContent || "").slice(0, 256));
    var ids = goatAttr(el, "aria-labelledby").split(/\\s+/);
    var root = typeof el.getRootNode === "function" ? el.getRootNode() : null;
    for (var k = 0; root && typeof root.getElementById === "function" && k < ids.length && k < 8; k += 1) {
      var ref = ids[k] ? root.getElementById(ids[k]) : null;
      if (ref) out.push(String(ref.textContent || "").slice(0, 256));
    }
    return out;
  }
  function goatSensitiveField(el) {
    if (!el) return false;
    var tag = String(el.tagName || "").toUpperCase();
    if (tag === "INPUT") {
      var type = goatText(el.type, goatAttr(el, "type") || "text").toLowerCase();
      if (goatExcludedTypes.indexOf(type) !== -1) return false;
      if (goatSecretTypes.indexOf(type) !== -1) return true;
    }
    if (goatMaskedByCss(el)) return true;
    var autocomplete = goatAttr(el, "autocomplete").toLowerCase().split(/\\s+/);
    for (var a = 0; a < autocomplete.length; a += 1) {
      var token = autocomplete[a];
      if (goatSecretAutocomplete.indexOf(token) !== -1 || token.indexOf("password") !== -1 || token.indexOf("cc-") === 0) return true;
    }
    var name = goatText(el.name, goatAttr(el, "name"));
    var id = goatText(el.id, goatAttr(el, "id"));
    var hints = [name, id, goatText(el.placeholder, goatAttr(el, "placeholder")), goatAttr(el, "aria-label"), goatText(el.title, goatAttr(el, "title"))];
    if (goatIsFormField(el)) {
      if (goatSecretNameRe.test(name) || goatSecretNameRe.test(id)) return true;
      hints = hints.concat(goatLabelTexts(el));
    }
    for (var h = 0; h < hints.length; h += 1) {
      if (!hints[h]) continue;
      var words = hints[h].replace(/([a-z0-9])([A-Z])/g, "$1 $2").replace(/([A-Z]+)([A-Z][a-z])/g, "$1 $2").replace(/[_-]+/g, " ");
      if (goatSecretLabelRe.test(hints[h]) || goatSecretLabelRe.test(words) || goatExtraWordsRe.test(words)) return true;
    }
    return false;
  }
  function goatHoldsSensitiveField(el) {
    if (!el) return false;
    var quick = 'input[type="password"],input[autocomplete*="password"],input[autocomplete*="cc-"]';
    if ((typeof el.matches === "function" && el.matches(quick)) || (typeof el.querySelector === "function" && el.querySelector(quick))) return true;
    if (goatSensitiveField(el)) return true;
    var all = typeof el.querySelectorAll === "function" ? el.querySelectorAll("*") : [];
    if (all.length > ${MAX_INSPECTED_DESCENDANTS}) return true;
    for (var i = 0; i < all.length; i += 1) {
      if (goatIsFormField(all[i]) ? goatSensitiveField(all[i]) : goatMaskedByCss(all[i])) return true;
    }
    return false;
  }
`;
