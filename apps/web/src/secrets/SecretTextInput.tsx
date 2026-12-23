// A text input for a secret. React copies a controlled value into the element's `value` attribute, where page HTML, DOM
// snapshots and extensions can read it. This input keeps the value in the DOM property only.
import { Input, type InputProps } from "../components/ui/input";

export function SecretTextInput({
  value,
  onValue,
  ...props
}: Omit<InputProps, "value" | "defaultValue" | "onChange" | "onValueChange" | "nativeInput" | "ref"> & {
  readonly value: string;
  readonly onValue: (value: string) => void;
}) {
  // Writes an outside change (a pasted key, a clear) into the DOM property once React has committed it.
  const writeValue = (element: HTMLInputElement | null) => {
    if (element && element.value !== value) element.value = value;
  };
  return (
    <Input
      {...props}
      nativeInput
      ref={writeValue}
      autoCorrect="off"
      autoCapitalize="off"
      spellCheck={false}
      onCopy={(event) => event.preventDefault()}
      onCut={(event) => event.preventDefault()}
      onChange={(event) => onValue(event.currentTarget.value)}
    />
  );
}
