// Unified 1.75px monochrome stroke SVG glyphs for GOAT 2 Settings navigation and drill-down chrome (ICON-SYSTEM-01).
import type { CSSProperties } from "react";
import { ComputerUseIcon, PhoneUseIcon } from "../components/icons/SurfaceUseIcons.tsx";

interface IconProps {
  readonly size?: number;
  readonly style?: CSSProperties;
}

const SVG_BASE = (size: number, style?: CSSProperties) => ({
  width: size,
  height: size,
  viewBox: "0 0 24 24",
  fill: "none",
  stroke: "currentColor",
  strokeWidth: 1.75,
  strokeLinecap: "round" as const,
  strokeLinejoin: "round" as const,
  "aria-hidden": true as const,
  style: { flexShrink: 0, display: "inline-block", ...style },
});

export function SettingsSlidersSvg({ size = 16, style }: IconProps) {
  return (
    <svg {...SVG_BASE(size, style)}>
      <line x1="4" y1="6" x2="20" y2="6" />
      <line x1="4" y1="12" x2="20" y2="12" />
      <line x1="4" y1="18" x2="20" y2="18" />
      <circle cx="9" cy="6" r="2" fill="var(--goat2-sidebar, #FAFAFA)" />
      <circle cx="15" cy="12" r="2" fill="var(--goat2-sidebar, #FAFAFA)" />
      <circle cx="10" cy="18" r="2" fill="var(--goat2-sidebar, #FAFAFA)" />
    </svg>
  );
}

export function SettingsAppearanceSvg({ size = 16, style }: IconProps) {
  return (
    <svg {...SVG_BASE(size, style)}>
      <circle cx="12" cy="12" r="9" />
      <path d="M12 3a9 9 0 0 0 0 18V3Z" fill="currentColor" stroke="none" opacity="0.22" />
      <path d="M12 3v18" />
    </svg>
  );
}

export function SettingsAccountSvg({ size = 16, style }: IconProps) {
  return (
    <svg {...SVG_BASE(size, style)}>
      <circle cx="12" cy="8" r="4" />
      <path d="M5 20a7 7 0 0 1 14 0" />
    </svg>
  );
}

export function SettingsProvidersSvg({ size = 16, style }: IconProps) {
  return (
    <svg {...SVG_BASE(size, style)}>
      <rect x="4" y="4" width="16" height="16" rx="3" />
      <rect x="9" y="9" width="6" height="6" rx="1" />
      <path d="M9 2v2M15 2v2M9 20v2M15 20v2M2 9h2M2 15h2M20 9h2M20 15h2" />
    </svg>
  );
}

export function SettingsBotsChannelsSvg({ size = 16, style }: IconProps) {
  return (
    <svg {...SVG_BASE(size, style)}>
      <path d="M21 12a8.5 8.5 0 0 1-12.3 7.6L3 21l1.4-5.7A8.5 8.5 0 1 1 21 12Z" />
      <circle cx="9.5" cy="12" r="0.85" fill="currentColor" stroke="none" />
      <circle cx="14.5" cy="12" r="0.85" fill="currentColor" stroke="none" />
    </svg>
  );
}

export function SettingsSkillsMcpSvg({ size = 16, style }: IconProps) {
  return (
    <svg {...SVG_BASE(size, style)}>
      <rect x="3.5" y="3.5" width="7" height="7" rx="1.5" />
      <rect x="13.5" y="3.5" width="7" height="7" rx="1.5" />
      <rect x="3.5" y="13.5" width="7" height="7" rx="1.5" />
      <path d="M17 13.5v7M13.5 17h7" />
    </svg>
  );
}

export function SettingsProjectsGitSvg({ size = 16, style }: IconProps) {
  return (
    <svg {...SVG_BASE(size, style)}>
      <path d="M3.5 6.5A2 2 0 0 1 5.5 4.5h4l2 2h7a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2v-11Z" />
    </svg>
  );
}

export function SettingsMemoryStorageSvg({ size = 16, style }: IconProps) {
  return (
    <svg {...SVG_BASE(size, style)}>
      <ellipse cx="12" cy="6" rx="7.5" ry="3" />
      <path d="M4.5 6v6c0 1.66 3.36 3 7.5 3s7.5-1.34 7.5-3V6" />
      <path d="M4.5 12v6c0 1.66 3.36 3 7.5 3s7.5-1.34 7.5-3v-6" />
    </svg>
  );
}

export function SettingsComputerUseSvg({ size = 16, style }: IconProps) {
  return (
    <ComputerUseIcon
      size={size}
      style={{ flexShrink: 0, display: "inline-block", ...style }}
    />
  );
}

export function SettingsBrowserSvg({ size = 16, style }: IconProps) {
  return (
    <svg {...SVG_BASE(size, style)}>
      <circle cx="12" cy="12" r="9" />
      <path d="M3.5 9.5h17M3.5 14.5h17" />
      <ellipse cx="12" cy="12" rx="4" ry="9" />
    </svg>
  );
}

export function SettingsVaultSvg({ size = 16, style }: IconProps) {
  return (
    <svg {...SVG_BASE(size, style)}>
      <rect x="4" y="10.5" width="16" height="10" rx="2.5" />
      <path d="M8 10.5V7.5a4 4 0 0 1 8 0v3" />
      <circle cx="12" cy="15.5" r="1.25" fill="currentColor" stroke="none" />
    </svg>
  );
}

export function SettingsSecuritySystemSvg({ size = 16, style }: IconProps) {
  return (
    <svg {...SVG_BASE(size, style)}>
      <path d="M12 3 5 6v5.5c0 4.5 3 7.7 7 9.5 4-1.8 7-5 7-9.5V6l-7-3Z" />
      <path d="m9.5 12 1.8 1.8 3.4-3.6" />
    </svg>
  );
}

export function SettingsFleetSvg({ size = 16, style }: IconProps) {
  return (
    <svg {...SVG_BASE(size, style)}>
      <rect x="3" y="4" width="18" height="6.5" rx="2" />
      <rect x="3" y="13.5" width="18" height="6.5" rx="2" />
      <circle cx="7" cy="7.25" r="0.8" fill="currentColor" stroke="none" />
      <circle cx="7" cy="16.75" r="0.8" fill="currentColor" stroke="none" />
    </svg>
  );
}

export function SettingsMachinesSvg({ size = 16, style }: IconProps) {
  return (
    <svg {...SVG_BASE(size, style)}>
      <path d="M4 6.5A1.5 1.5 0 0 1 5.5 5h13A1.5 1.5 0 0 1 20 6.5V16H4Z" />
      <path d="M2 19h20" />
    </svg>
  );
}

export function SettingsDevicesSvg({ size = 16, style }: IconProps) {
  return (
    <PhoneUseIcon
      size={size}
      style={{ flexShrink: 0, display: "inline-block", ...style }}
    />
  );
}

export function SettingsArrowLeftSvg({ size = 14, style }: IconProps) {
  return (
    <svg {...SVG_BASE(size, style)}>
      <path d="M19 12H5m6-6-6 6 6 6" />
    </svg>
  );
}

export function SettingsChevronRightSvg({ size = 14, style }: IconProps) {
  return (
    <svg {...SVG_BASE(size, style)}>
      <path d="m9 6 6 6-6 6" />
    </svg>
  );
}
