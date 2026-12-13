import { SegmentedControl } from "../../components/ui/SegmentedControl";
import { useSafeGT } from "../../i18n/safeGT";

export function FileModeSwitch(props: {
  readonly rendered: boolean;
  readonly onChange: (rendered: boolean) => void;
}) {
  const gt = useSafeGT();
  return (
    <SegmentedControl
      className="mx-4 my-2"
      role="tab"
      options={[
        { value: "preview", label: gt("Preview", { $context: "File viewer" }) },
        { value: "source", label: gt("Source", { $context: "File viewer" }) },
      ]}
      selected={props.rendered ? "preview" : "source"}
      onSelect={(mode) => props.onChange(mode === "preview")}
    />
  );
}
