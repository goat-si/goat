import type { ReactNode } from "react";

export interface WebhookIconProps {
  readonly size?: number;
}

interface IconFrameProps {
  readonly size: number | undefined;
  readonly children: ReactNode;
}

function IconFrame({ size = 16, children }: IconFrameProps) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.75"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      focusable="false"
      style={{ display: "block", flexShrink: 0 }}
    >
      {children}
    </svg>
  );
}

export function WebhookLinkIcon({ size }: WebhookIconProps) {
  return (
    <IconFrame size={size}>
      <path d="M10 13a5 5 0 0 0 7.54.54l2-2a5 5 0 0 0-7.07-7.07l-1.15 1.15" />
      <path d="M14 11a5 5 0 0 0-7.54-.54l-2 2a5 5 0 0 0 7.07 7.07l1.14-1.14" />
    </IconFrame>
  );
}

export function WebhookKeyIcon({ size }: WebhookIconProps) {
  return (
    <IconFrame size={size}>
      <circle cx="8" cy="15" r="4" />
      <path d="m10.85 12.15 8.15-8.15M15 7l2 2M17 5l2 2" />
    </IconFrame>
  );
}

export function WebhookBranchIcon({ size }: WebhookIconProps) {
  return (
    <IconFrame size={size}>
      <circle cx="6" cy="5" r="2" />
      <circle cx="6" cy="19" r="2" />
      <circle cx="18" cy="6" r="2" />
      <path d="M6 7v10M18 8v2a6 6 0 0 1-6 6H9" />
    </IconFrame>
  );
}

export function WebhookHashIcon({ size }: WebhookIconProps) {
  return (
    <IconFrame size={size}>
      <path d="M10 3 8 21M16 3l-2 18M4 9h16M3 15h16" />
    </IconFrame>
  );
}

export function WebhookShieldCheckIcon({ size }: WebhookIconProps) {
  return (
    <IconFrame size={size}>
      <path d="M12 3 4.5 6v5.5c0 4.6 3.1 7.9 7.5 9.5 4.4-1.6 7.5-4.9 7.5-9.5V6L12 3Z" />
      <path d="m8.5 12 2.25 2.25 4.75-5" />
    </IconFrame>
  );
}

export function WebhookCodeIcon({ size }: WebhookIconProps) {
  return (
    <IconFrame size={size}>
      <path d="m8 9-3 3 3 3M16 9l3 3-3 3M14 5l-4 14" />
    </IconFrame>
  );
}

export function CopyIcon({ size }: WebhookIconProps) {
  return (
    <IconFrame size={size}>
      <rect x="8" y="8" width="12" height="12" rx="2" />
      <path d="M16 8V6a2 2 0 0 0-2-2H6a2 2 0 0 0-2 2v8a2 2 0 0 0 2 2h2" />
    </IconFrame>
  );
}

export function CheckIcon({ size }: WebhookIconProps) {
  return (
    <IconFrame size={size}>
      <path d="m5 12 4 4L19 6" />
    </IconFrame>
  );
}

export function CrossIcon({ size }: WebhookIconProps) {
  return (
    <IconFrame size={size}>
      <path d="M18 6 6 18M6 6l12 12" />
    </IconFrame>
  );
}

export function RotateIcon({ size }: WebhookIconProps) {
  return (
    <IconFrame size={size}>
      <path d="M20 6v5h-5" />
      <path d="M19.1 11a7.5 7.5 0 1 0-.7 5.2" />
    </IconFrame>
  );
}

export function CaptureIcon({ size }: WebhookIconProps) {
  return (
    <IconFrame size={size}>
      <path d="M8 3H5a2 2 0 0 0-2 2v3M16 3h3a2 2 0 0 1 2 2v3M8 21H5a2 2 0 0 1-2-2v-3M16 21h3a2 2 0 0 0 2-2v-3" />
      <circle cx="12" cy="12" r="3" />
    </IconFrame>
  );
}

export function TestPlayIcon({ size }: WebhookIconProps) {
  return (
    <IconFrame size={size}>
      <circle cx="12" cy="12" r="9" />
      <path d="m10 8 6 4-6 4Z" />
    </IconFrame>
  );
}

export function DeliveriesIcon({ size }: WebhookIconProps) {
  return (
    <IconFrame size={size}>
      <path d="M4 4h16v13H4z" />
      <path d="M4 13h4l2 3h4l2-3h4M8 8h8" />
    </IconFrame>
  );
}

export function ReplayIcon({ size }: WebhookIconProps) {
  return (
    <IconFrame size={size}>
      <path d="M3 4v6h6" />
      <path d="M3.6 10a9 9 0 1 1 .8 7.2" />
      <path d="m10 9 5 3-5 3Z" />
    </IconFrame>
  );
}

export function PlusIcon({ size }: WebhookIconProps) {
  return (
    <IconFrame size={size}>
      <path d="M12 5v14M5 12h14" />
    </IconFrame>
  );
}

export function TrashIcon({ size }: WebhookIconProps) {
  return (
    <IconFrame size={size}>
      <path d="M4 7h16M9 7V4h6v3M6 7l1 14h10l1-14M10 11v6M14 11v6" />
    </IconFrame>
  );
}

export function ChevronDownIcon({ size }: WebhookIconProps) {
  return (
    <IconFrame size={size}>
      <path d="m6 9 6 6 6-6" />
    </IconFrame>
  );
}

export function ChevronRightIcon({ size }: WebhookIconProps) {
  return (
    <IconFrame size={size}>
      <path d="m9 6 6 6-6 6" />
    </IconFrame>
  );
}
