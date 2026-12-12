// @ts-check
import rule from "../src/rules/ime-enter-guard.js";
import { code, ruleTester } from "./helpers.js";

const file = "apps/web/src/chat/ReplyField.tsx";
const missingGuard = (/** @type {string} */ handler, /** @type {string} */ element) => ({
  messageId: "missingGuard",
  data: { handler, element },
});

ruleTester().run("ime-enter-guard", rule, {
  valid: [
    {
      filename: file,
      code: "const f = <input onKeyDown={(e) => { if (e.nativeEvent.isComposing) return; if (e.key === \"Enter\") submit(); }} />;",
    },
    {
      filename: file,
      code: "const f = <textarea onKeyDown={(e) => { if (e.keyCode === 229) return; if (e.key === \"Enter\") send(); }} />;",
    },
    {
      filename: file,
      code: "const f = <input onKeyDown={(e) => { if (isImeComposingKeyEvent(e)) return; if (e.key === \"Enter\") submit(); }} />;",
    },
    {
      filename: file,
      code: "const f = <input onKeyDown={(e) => { if (isImeComposingEvent(e)) return; if (e.key === \"Enter\") submit(); }} />;",
    },
    {
      filename: file,
      code: "const f = <input onKeyDown={(e) => { if (compositionRef.current) return; if (e.key === \"Enter\") submit(); }} />;",
    },
    {
      filename: file,
      code: "const f = <input onKeyDown={(e) => { if (compositionStateRef.current) return; if (e.key === \"Enter\") submit(); }} />;",
    },
    {
      name: "a listed wrapper with a non-text type",
      filename: file,
      code: "const f = <Input type=\"password\" onKeyDown={(e) => e.key === \"Enter\" && submit()} />;",
      options: [{ components: ["Input"] }],
    },
    {
      filename: file,
      code: "const f = <input onKeyDown={(e) => { if (composingRef.current) return; if (e.key === \"Enter\") submit(); }} />;",
    },
    {
      filename: file,
      code: "const f = <input onKeyDown={(e) => { if (e.key === \"Process\") return; if (e.key === \"Enter\") submit(); }} />;",
    },
    {
      name: "a guard inside a helper the handler calls",
      filename: file,
      code: code(
        "function typingIme(e) { return e.nativeEvent.isComposing; }",
        "const f = <input onKeyDown={(e) => { if (typingIme(e)) return; if (e.key === \"Enter\") submit(); }} />;",
      ),
    },
    {
      name: "an element that tracks composition itself",
      filename: file,
      code: "const f = <textarea onCompositionStart={start} onCompositionEnd={end} onKeyDown={(e) => e.key === \"Enter\" && send()} />;",
    },
    { filename: file, code: "const f = <input type=\"checkbox\" onKeyDown={(e) => e.key === \"Enter\" && toggle()} />;" },
    { filename: file, code: "const f = <input type=\"number\" onKeyDown={(e) => e.key === \"Enter\" && apply()} />;" },
    { filename: file, code: "const f = <div contentEditable={false} onKeyDown={(e) => e.key === \"Enter\" && save()} />;" },
    { filename: file, code: "const f = <input onKeyDown={(e) => { if (e.key === \"Escape\") close(); }} />;" },
    { filename: file, code: "const f = <input onKeyDown={props.onKeyDown} />;" },
    { filename: file, code: "const f = <button onKeyDown={(e) => e.key === \"Enter\" && open()} />;" },
    { filename: file, code: "const f = <ImeInput onKeyDown={(e) => { if (e.key === \"Enter\") submit(); }} />;" },
    { filename: file, code: "const f = <ImeTextarea onKeyDown={(e) => { if (e.key === \"Enter\") submit(); }} />;" },
    { filename: file, code: "const f = <ComposerPromptEditor onKeyDown={(e) => { if (e.key === \"Enter\") submit(); }} />;" },
    { filename: "apps/web/src/chat/ReplyField.test.tsx", code: "const f = <input onKeyDown={(e) => e.key === \"Enter\" && submit()} />;" },
  ],
  invalid: [
    {
      filename: file,
      code: "const f = <input onKeyDown={(e) => { if (e.key === \"Enter\") submit(); }} />;",
      errors: [missingGuard("onKeyDown", "input")],
    },
    {
      filename: file,
      code: "const f = <input type=\"search\" onKeyPress={(e) => e.key === \"Enter\" && search()} />;",
      errors: [missingGuard("onKeyPress", "input")],
    },
    {
      name: "a useCallback handler on a textarea",
      filename: file,
      code: code(
        "export function Reply() {",
        "  const onKeyDown = useCallback((e) => {",
        "    if (e.key === \"Enter\" && !e.shiftKey) send();",
        "  }, []);",
        "  return <textarea onKeyDown={onKeyDown} />;",
        "}",
      ),
      errors: [missingGuard("onKeyDown", "textarea")],
    },
    {
      name: "a switch over the key in a function declaration",
      filename: file,
      code: code(
        "function onKey(e) {",
        "  switch (e.key) {",
        "    case \"Enter\":",
        "      submit();",
        "      break;",
        "  }",
        "}",
        "export const Field = () => <input onKeyDown={onKey} />;",
      ),
      errors: [missingGuard("onKeyDown", "input")],
    },
    {
      filename: file,
      code: "const f = <input onKeyDown={(e) => { if (e.keyCode === 13) submit(); }} />;",
      errors: [missingGuard("onKeyDown", "input")],
    },
    {
      filename: file,
      code: "const f = <div contentEditable onKeyDown={(e) => e.key === \"Enter\" && save()} />;",
      errors: [missingGuard("onKeyDown", "div")],
    },
    {
      name: "an Enter test inside a helper the handler calls",
      filename: file,
      code: code(
        "function handle(e) { if (e.key === \"Enter\") go(); }",
        "const f = <input onKeyDown={(e) => handle(e)} />;",
      ),
      errors: [missingGuard("onKeyDown", "input")],
    },
    {
      name: "a composer ref is not a composition flag",
      filename: file,
      code: "const f = <textarea onKeyDown={(e) => { if (e.key === \"Enter\") composerRef.current.send(); }} />;",
      errors: [missingGuard("onKeyDown", "textarea")],
    },
    {
      name: "a design-system input listed in components",
      filename: file,
      code: "const f = <Input onKeyDown={(e) => e.key === \"Enter\" && submit()} />;",
      options: [{ components: ["Input"] }],
      errors: [missingGuard("onKeyDown", "Input")],
    },
    {
      name: "a variable that only mentions composition is not a guard",
      filename: file,
      code: "const f = <input onKeyDown={(e) => { const compositionId = 1; if (e.key === \"Enter\") submit(compositionId); }} />;",
      errors: [missingGuard("onKeyDown", "input")],
    },
    {
      filename: file,
      code: "const f = <textarea onKeyDown={(e) => { if ([\"Enter\", \"NumpadEnter\"].includes(e.key)) send(); }} />;",
      errors: [missingGuard("onKeyDown", "textarea")],
    },
    {
      name: "a member element named by its last part",
      filename: file,
      code: "const f = <motion.input onKeyDown={(e) => e.key === \"Enter\" && submit()} />;",
      errors: [missingGuard("onKeyDown", "motion.input")],
    },
  ],
});
