// Monochrome 1.75px stroke currentColor SVG icons for Help & Report dialogs (DESIGN.md ICON-SYSTEM-01).
// Keeps apps/web/src/help/ cleanly decoupled from the lifted icon modules.
import type { CSSProperties, SVGProps } from "react";

export type HelpIconProps = SVGProps<SVGSVGElement> & { readonly style?: CSSProperties };
export type HelpIconComponent = (props: HelpIconProps) => React.JSX.Element;

function Svg({ children, ...props }: HelpIconProps) {
  return (
    <svg
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth={1.75}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      {...props}
    >
      {children}
    </svg>
  );
}

export function BookOpenIcon(props: HelpIconProps) {
  return (
    <Svg {...props}>
      <path d="M2 5.5A2.5 2.5 0 0 1 4.5 3H10a2 2 0 0 1 2 2v15a2 2 0 0 0-2-2H4.5A2.5 2.5 0 0 0 2 20.5z" />
      <path d="M22 5.5A2.5 2.5 0 0 0 19.5 3H14a2 2 0 0 0-2 2v15a2 2 0 0 1 2-2h5.5a2.5 2.5 0 0 1 2.5 2.5z" />
    </Svg>
  );
}

export function LaptopIcon(props: HelpIconProps) {
  return (
    <Svg {...props}>
      <rect x="4" y="5" width="16" height="11" rx="2" />
      <path d="M2 19h20" />
    </Svg>
  );
}

export function BotIcon(props: HelpIconProps) {
  return (
    <Svg {...props}>
      <rect x="4" y="7" width="16" height="12" rx="3" />
      <path d="M12 3v4" />
      <circle cx="9.5" cy="13" r="1" fill="currentColor" stroke="none" />
      <circle cx="14.5" cy="13" r="1" fill="currentColor" stroke="none" />
    </Svg>
  );
}

export function BrainIcon(props: HelpIconProps) {
  return (
    <Svg {...props}>
      <path d="M9.5 4.5a3 3 0 0 0-3 3v.5a3 3 0 0 0-2 2.8A3 3 0 0 0 6 13.5a3 3 0 0 0 3 3.5h.5V4.5z" />
      <path d="M14.5 4.5a3 3 0 0 1 3 3v.5a3 3 0 0 1 2 2.8A3 3 0 0 1 18 13.5a3 3 0 0 1-3 3.5h-.5V4.5z" />
    </Svg>
  );
}

export function BugIcon(props: HelpIconProps) {
  return (
    <Svg {...props}>
      <rect x="8" y="8" width="8" height="11" rx="4" />
      <path d="M9 8V6a3 3 0 0 1 6 0v2" />
      <path d="M4 13h4M16 13h4M5 9l3 1M19 9l-3 1M5 17l3-1M19 17l-3-1" />
    </Svg>
  );
}

export function SearchIcon(props: HelpIconProps) {
  return (
    <Svg {...props}>
      <circle cx="11" cy="11" r="7" />
      <path d="m20 20-3.5-3.5" />
    </Svg>
  );
}

export function XIcon(props: HelpIconProps) {
  return (
    <Svg {...props}>
      <path d="M18 6 6 18M6 6l12 12" />
    </Svg>
  );
}

export function ShieldIcon(props: HelpIconProps) {
  return (
    <Svg {...props}>
      <path d="M12 3 5 6v6c0 4.5 3 7.5 7 9 4-1.5 7-4.5 7-9V6z" />
    </Svg>
  );
}

export function CopyIcon(props: HelpIconProps) {
  return (
    <Svg {...props}>
      <rect x="9" y="9" width="11" height="11" rx="2" />
      <path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1" />
    </Svg>
  );
}

export function CheckIcon(props: HelpIconProps) {
  return (
    <Svg {...props}>
      <path d="m5 12 4.5 4.5L19 7" />
    </Svg>
  );
}

export function DownloadIcon(props: HelpIconProps) {
  return (
    <Svg {...props}>
      <path d="M12 4v11m0 0-4-4m4 4 4-4M4 19h16" />
    </Svg>
  );
}

export function FileTextIcon(props: HelpIconProps) {
  return (
    <Svg {...props}>
      <path d="M6 3h8l4 4v14H6z" />
      <path d="M14 3v4h4M9 12h6M9 16h6" />
    </Svg>
  );
}
