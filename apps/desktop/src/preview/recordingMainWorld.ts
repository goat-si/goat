// This self-contained hook runs in the page, where scripts can see its key. Keep secret decisions in the host.
// Mask new shadow roots synchronously until the isolated world adopts them, even if the page replaces its sheets.

export function recordingMainWorldHook(key: string, maskCss: string, pendingCss: string, bindingName: string): boolean {
  const scope = globalThis as unknown as Record<string, unknown>;
  const slot = key + "Main";
  if (Object.prototype.hasOwnProperty.call(scope, slot)) return true;
  const documentSheets = Object.getOwnPropertyDescriptor(Document.prototype, "adoptedStyleSheets");
  const rootSheets = Object.getOwnPropertyDescriptor(ShadowRoot.prototype, "adoptedStyleSheets");
  const attachDescriptor = Object.getOwnPropertyDescriptor(Element.prototype, "attachShadow");
  const nativeAttach = attachDescriptor?.value as ((this: Element, init: ShadowRootInit) => ShadowRoot) | undefined;
  if (
    !documentSheets?.get ||
    !documentSheets.set ||
    !rootSheets?.get ||
    !rootSheets.set ||
    attachDescriptor === undefined ||
    typeof nativeAttach !== "function"
  )
    return false;
  const getDocumentSheets = documentSheets.get;
  const setDocumentSheets = documentSheets.set;
  const getRootSheets = rootSheets.get;
  const setRootSheets = rootSheets.set;
  const mask = new CSSStyleSheet();
  mask.replaceSync(maskCss);
  const pending = new CSSStyleSheet();
  pending.replaceSync(pendingCss);
  // Taken now, before the page runs: a page deleting the global later does not stop the reports.
  const binding = scope[bindingName];
  const report = typeof binding === "function" ? (binding as (payload: string) => void) : undefined;
  const ours = (sheet: unknown): boolean => {
    if (sheet === mask || sheet === pending) return true;
    try {
      const rules = (sheet as CSSStyleSheet).cssRules;
      for (let index = 0; index < rules.length; index++)
        if (((rules[index] as CSSStyleRule).selectorText ?? "").includes(key)) return true;
    } catch {
      // Not a stylesheet: the native setter below throws the page's TypeError.
    }
    return false;
  };
  const keepOurs = (get: () => unknown, set: (value: unknown) => void) =>
    function (this: unknown, value: unknown) {
      const next = Array.from(value as Iterable<unknown>);
      for (const sheet of get.call(this) as Iterable<unknown>) if (ours(sheet) && !next.includes(sheet)) next.push(sheet);
      set.call(this, next);
    };
  const touched = new Set<ShadowRoot>();
  const attachShadow = {
    attachShadow(this: Element, init: ShadowRootInit): ShadowRoot {
      const root = nativeAttach.call(this, init);
      try {
        setRootSheets.call(root, [...(getRootSheets.call(root) as CSSStyleSheet[]), mask, pending]);
        touched.add(root);
      } catch {
        // The isolated world finds the root on its next scan and reports it bare (recording goes private).
      }
      try {
        report?.("");
      } catch {
        // The periodic scan is the backstop.
      }
      return root;
    },
  }.attachShadow;
  Object.defineProperty(Document.prototype, "adoptedStyleSheets", { ...documentSheets, set: keepOurs(getDocumentSheets, setDocumentSheets) });
  Object.defineProperty(ShadowRoot.prototype, "adoptedStyleSheets", { ...rootSheets, set: keepOurs(getRootSheets, setRootSheets) });
  Object.defineProperty(Element.prototype, "attachShadow", { ...attachDescriptor, value: attachShadow });
  Object.defineProperty(scope, slot, {
    configurable: true,
    enumerable: false,
    writable: false,
    value: (): boolean => {
      Object.defineProperty(Document.prototype, "adoptedStyleSheets", documentSheets);
      Object.defineProperty(ShadowRoot.prototype, "adoptedStyleSheets", rootSheets);
      Object.defineProperty(Element.prototype, "attachShadow", attachDescriptor);
      for (const root of touched) {
        try {
          setRootSheets.call(
            root,
            (getRootSheets.call(root) as CSSStyleSheet[]).filter((sheet) => sheet !== mask && sheet !== pending),
          );
        } catch {
          // A root of a document being torn down.
        }
      }
      touched.clear();
      delete scope[slot];
      return true;
    },
  });
  return true;
}
