// Bespoke monochrome SVG icon family for GOAT 2's three interactive agent surfaces:
// Computer Use, Phone Use, and Browser Use (DESIGN.md ICON-SYSTEM-01 & FE-COLOR-RESTRAINT-01).
// Pure `currentColor` strokes + subtle translucent screen fill adapt cleanly to Light and Dark.
import type { SVGProps } from "react";

export type SurfaceUseKind = "browser" | "computer" | "phone";

export interface SurfaceUseIconProps extends SVGProps<SVGSVGElement> {
  readonly size?: number | string | undefined;
}

function sizeProps(size: number | string | undefined): {
  readonly width?: number | string;
  readonly height?: number | string;
} {
  return size === undefined ? {} : { width: size, height: size };
}

/** Architectural studio display with sculpted stand and poised agent cursor (Computer Use). */
export function ComputerUseIcon({
  size,
  className,
  style,
  "aria-hidden": ariaHidden = true,
  ...rest
}: SurfaceUseIconProps) {
  return (
    <svg
      viewBox="0 0 24 24"
      fill="none"
      aria-hidden={ariaHidden}
      data-surface-icon="computer"
      className={className}
      style={style}
      {...sizeProps(size)}
      {...rest}
    >
      <rect
        x="2.25"
        y="3.25"
        width="19.5"
        height="13.25"
        rx="3"
        fill="currentColor"
        fillOpacity="0.09"
        stroke="currentColor"
        strokeWidth="1.75"
        strokeLinejoin="round"
      />
      <path
        d="M10.1 16.5V18.35C10.1 19.35 9.2 20.15 8 20.25H16C14.8 20.15 13.9 19.35 13.9 18.35V16.5Z"
        fill="currentColor"
      />
      <line
        x1="7.75"
        y1="20.4"
        x2="16.25"
        y2="20.4"
        stroke="currentColor"
        strokeWidth="1.75"
        strokeLinecap="round"
      />
      <path
        d="M9.75 6.8L15.1 10.05C15.42 10.25 15.32 10.74 14.95 10.81L12.78 11.22L13.68 12.88C13.85 13.2 13.73 13.6 13.41 13.77C13.09 13.94 12.69 13.82 12.52 13.5L11.62 11.84L10.16 13.26C9.89 13.52 9.45 13.33 9.45 12.96V7.16C9.45 6.82 9.46 6.62 9.75 6.8Z"
        fill="currentColor"
      />
    </svg>
  );
}

/** Frameless rounded smartphone with pill speaker, home bar, and touch-tap reticle (Phone Use). */
export function PhoneUseIcon({
  size,
  className,
  style,
  "aria-hidden": ariaHidden = true,
  ...rest
}: SurfaceUseIconProps) {
  return (
    <svg
      viewBox="0 0 24 24"
      fill="none"
      aria-hidden={ariaHidden}
      data-surface-icon="phone"
      className={className}
      style={style}
      {...sizeProps(size)}
      {...rest}
    >
      <rect
        x="5.75"
        y="2.25"
        width="12.5"
        height="19.5"
        rx="3"
        fill="currentColor"
        fillOpacity="0.09"
        stroke="currentColor"
        strokeWidth="1.75"
        strokeLinejoin="round"
      />
      <line
        x1="10.25"
        y1="5.25"
        x2="13.75"
        y2="5.25"
        stroke="currentColor"
        strokeWidth="1.5"
        strokeLinecap="round"
      />
      <circle
        cx="12"
        cy="12"
        r="3.1"
        stroke="currentColor"
        strokeWidth="1.45"
      />
      <circle cx="12" cy="12" r="1.35" fill="currentColor" />
      <line
        x1="9.75"
        y1="18.75"
        x2="14.25"
        y2="18.75"
        stroke="currentColor"
        strokeWidth="1.5"
        strokeLinecap="round"
      />
    </svg>
  );
}

/** Rounded browser window with top chrome dots, address pill, and web globe reticle (Browser Use). */
export function BrowserUseIcon({
  size,
  className,
  style,
  "aria-hidden": ariaHidden = true,
  ...rest
}: SurfaceUseIconProps) {
  return (
    <svg
      viewBox="0 0 24 24"
      fill="none"
      aria-hidden={ariaHidden}
      data-surface-icon="browser"
      className={className}
      style={style}
      {...sizeProps(size)}
      {...rest}
    >
      <rect
        x="2.5"
        y="3.25"
        width="19"
        height="17.5"
        rx="3"
        fill="currentColor"
        fillOpacity="0.09"
        stroke="currentColor"
        strokeWidth="1.75"
        strokeLinejoin="round"
      />
      <line
        x1="2.5"
        y1="8.25"
        x2="21.5"
        y2="8.25"
        stroke="currentColor"
        strokeWidth="1.65"
      />
      <circle cx="5.75" cy="5.75" r="0.85" fill="currentColor" />
      <circle cx="8.35" cy="5.75" r="0.85" fill="currentColor" />
      <line
        x1="11.25"
        y1="5.75"
        x2="18.25"
        y2="5.75"
        stroke="currentColor"
        strokeWidth="1.5"
        strokeLinecap="round"
      />
      <circle
        cx="12"
        cy="14.4"
        r="3.75"
        stroke="currentColor"
        strokeWidth="1.45"
      />
      <ellipse
        cx="12"
        cy="14.4"
        rx="1.65"
        ry="3.75"
        stroke="currentColor"
        strokeWidth="1.3"
      />
      <line
        x1="8.35"
        y1="14.4"
        x2="15.65"
        y2="14.4"
        stroke="currentColor"
        strokeWidth="1.3"
      />
    </svg>
  );
}

/** Renders the matching bespoke surface icon for Browser, Computer, or Phone activity. */
export function SurfaceUseIcon({
  surface,
  ...rest
}: SurfaceUseIconProps & { readonly surface: SurfaceUseKind }) {
  switch (surface) {
    case "browser":
      return <BrowserUseIcon {...rest} />;
    case "computer":
      return <ComputerUseIcon {...rest} />;
    case "phone":
      return <PhoneUseIcon {...rest} />;
  }
}
