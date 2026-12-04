import { CheckIcon } from "../solar";
import { Select, SelectItem, SelectPopup, SelectTrigger, SelectValue } from "./select";

/** Single-choice menu. Callers supply localized option labels and an accessible field name. */
export function OptionSelect<T extends string>({
  label,
  value,
  options,
  onChange,
  disabled,
  variant = "default",
}: {
  label: string;
  value: T;
  options: readonly { value: T; label: string; disabled?: boolean }[];
  onChange: (value: T) => void;
  disabled?: boolean;
  variant?: "default" | "ghost";
}) {
  return (
    <Select<T>
      value={value}
      items={options}
      disabled={disabled}
      onValueChange={(next) => {
        if (next !== null) onChange(next);
      }}
    >
      <SelectTrigger
        aria-label={label}
        size="compact"
        variant={variant}
        className="max-w-full min-w-0"
      >
        <SelectValue />
      </SelectTrigger>
      <SelectPopup
        alignItemWithTrigger={false}
        className="min-w-40 max-w-[min(24rem,var(--available-width))]"
      >
        {options.map((option) => (
          <SelectItem
            key={option.value}
            value={option.value}
            disabled={option.disabled}
            label={option.label}
          >
            <span className="flex items-center gap-2">
              <span
                aria-hidden="true"
                className="grid size-4 shrink-0 place-items-center text-muted-foreground"
              >
                {option.value === value && <CheckIcon className="size-3.5" />}
              </span>
              <span className="min-w-0 whitespace-normal break-words">{option.label}</span>
            </span>
          </SelectItem>
        ))}
      </SelectPopup>
    </Select>
  );
}
