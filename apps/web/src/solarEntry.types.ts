// The typed contract of solarEntry.ts, the solar icons GOAT 2 code imports outside the surfaces barrel (PART_HOT W4 §6
// W1); solarEntry.ts implements these declarations from the lifted components/solar barrel. Declarations only; to give GOAT 2 one more
// icon, declare it here and re-export it in solarEntry.ts.
import type { ReactElement, SVGProps } from "react";

export interface IconProps extends SVGProps<SVGSVGElement> {
  readonly size?: number | string;
  /** Accepted for call-site compatibility; Solar glyphs keep their own stroke weight. */
  readonly absoluteStrokeWidth?: boolean;
}

export type IconComponent = ((props: IconProps) => ReactElement) & { displayName?: string };

export declare const CheckIcon: IconComponent;
export declare const ChevronDownIcon: IconComponent;
export declare const CircleAlertIcon: IconComponent;
export declare const CopyIcon: IconComponent;
export declare const ExternalLinkIcon: IconComponent;
export declare const LaptopIcon: IconComponent;
export declare const LockIcon: IconComponent;
export declare const MessageSquareIcon: IconComponent;
export declare const RefreshCwIcon: IconComponent;
export declare const SendIcon: IconComponent;
export declare const ServerIcon: IconComponent;
export declare const ShieldCheckIcon: IconComponent;
export declare const SmartphoneIcon: IconComponent;
export declare const TriangleAlertIcon: IconComponent;
export declare const UserRoundIcon: IconComponent;
export declare const XIcon: IconComponent;
