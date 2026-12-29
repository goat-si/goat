// Use the native setter from the element's own realm for iframe controls.
// Restore React's previous tracked value before dispatching events so React detects the change.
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
