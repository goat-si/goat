import type { ColorValue } from "react-native";
import { ComputerUseIcon } from "../../components/ui/SurfaceUseIcons";

export function BrowserAppIcon(props: {
  readonly size: number;
  readonly color?: ColorValue;
  readonly colorClassName?: string;
}) {
  return (
    <ComputerUseIcon
      size={props.size}
      color={props.color}
      colorClassName={props.colorClassName}
    />
  );
}
