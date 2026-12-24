// Page source that writes a form control's value the way a person's edit looks to the page's framework.

/**
 * Function declarations to place inside a page function body:
 * goatWriteValue(el, next) sets the value with the native setter of the element's own document (an element in an iframe
 * has another realm than the caller) and returns the previous value.
 * goatNotifyValue(el, previous) resets React's value tracker to the previous value, so React sees a change, then sends
 * composed input and change events that cross shadow roots.
 * goatCommitValue(el, next) does both.
 */
export const OWNER_REALM_VALUE_SOURCE = `
  function goatRealmOf(el) {
    var view = el.ownerDocument && el.ownerDocument.defaultView;
    return view || (typeof window === "undefined" ? globalThis : window);
  }
  function goatWriteValue(el, next) {
    var tag = String(el.tagName || "").toUpperCase();
    var owner = goatRealmOf(el)[tag === "SELECT" ? "HTMLSelectElement" : tag === "TEXTAREA" ? "HTMLTextAreaElement" : "HTMLInputElement"];
    var native = owner && owner.prototype ? Object.getOwnPropertyDescriptor(owner.prototype, "value") : undefined;
    var previous = el.value;
    if (native && typeof native.set === "function") native.set.call(el, next);
    else el.value = next;
    return previous;
  }
  function goatNotifyValue(el, previous, inputEvent) {
    var tracker = el._valueTracker;
    if (tracker && typeof tracker.setValue === "function") tracker.setValue(previous);
    var PageEvent = goatRealmOf(el).Event || Event;
    el.dispatchEvent(inputEvent || new PageEvent("input", { bubbles: true, composed: true }));
    el.dispatchEvent(new PageEvent("change", { bubbles: true, composed: true }));
  }
  function goatCommitValue(el, next) {
    goatNotifyValue(el, goatWriteValue(el, next));
  }
`;
