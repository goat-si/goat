import { useGT } from "gt-react";

type Audience = "auto" | "all" | "note";

export function RoomAudiencePicker({
  value,
  disabled,
  onChange,
}: {
  value: Audience;
  disabled: boolean;
  onChange: (value: Audience) => void;
}) {
  const gt = useGT();
  return (
    <select
      aria-label={gt("Reply mode")}
      value={value}
      disabled={disabled}
      className="rounded-md border border-border bg-background px-2 py-1 text-xs"
      onChange={({ currentTarget }) => {
        const next = currentTarget.value;
        if (next === "auto" || next === "all" || next === "note") onChange(next);
      }}
    >
      <option value="auto">{gt("Default responder")}</option>
      <option value="all">{gt("@All members")}</option>
      <option value="note">{gt("Note only")}</option>
    </select>
  );
}
