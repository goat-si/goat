// A text input for a secret. React copies a controlled value into the element's `value` attribute, where page HTML, DOM
// snapshots and extensions can read it. This input keeps the value in the DOM property only.
import { useLayoutEffect, useRef } from "react";
import { Input, type InputProps } from "./ui/input";

export function SecretTextInput({
  value,
  onValue,
  ...props
}: Omit<InputProps, "value" | "defaultValue" | "onChange" | "onValueChange" | "nativeInput" | "ref"> & {
  readonly value: string;
  readonly onValue: (value: string) => void;
}) {
  const ref = useRef<HTMLInputElement>(null);
  // ratchet-allow react-effect-hooks -- Writes an outside change (a pasted key, a clear) into the DOM property.
  useLayoutEffect(() => {
    if (ref.current && ref.current.value !== value) ref.current.value = value;
  }, [value]);
  return (
    <Input
      {...props}
      nativeInput
      ref={ref}
      autoCorrect="off"
      autoCapitalize="off"
      spellCheck={false}
      onCopy={(event) => event.preventDefault()}
      onCut={(event) => event.preventDefault()}
      onChange={(event) => onValue(event.currentTarget.value)}
    />
  );
}
