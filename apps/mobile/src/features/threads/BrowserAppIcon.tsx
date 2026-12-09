import type { ColorValue } from "react-native";
import {
  SurfaceUseIcon,
  type MobileSurfaceUseKind,
} from "../../components/ui/SurfaceUseIcons";

export function BrowserAppIcon(props: {
  readonly surface?: MobileSurfaceUseKind;
  readonly size: number;
  readonly color?: ColorValue;
  readonly colorClassName?: string;
}) {
  return (
    <SurfaceUseIcon
      surface={props.surface ?? "computer"}
      size={props.size}
      color={props.color}
      colorClassName={props.colorClassName}
    />
  );
}
