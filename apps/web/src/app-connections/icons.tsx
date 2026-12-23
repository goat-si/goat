// App Connections' own line icons: 24-unit grid, 1.75 stroke, currentColor (DESIGN.md ICON-SYSTEM-01).
import type { ReactNode } from "react";

function Line({ size, children }: { readonly size: number; readonly children: ReactNode }) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth={1.75} strokeLinecap="round" strokeLinejoin="round" aria-hidden="true" focusable="false" style={{ display: "block", flexShrink: 0 }}>
      {children}
    </svg>
  );
}

export const CloseIcon = ({ size = 16 }: { readonly size?: number }) => <Line size={size}><path d="M18 6 6 18M6 6l12 12" /></Line>;
export const BackIcon = ({ size = 16 }: { readonly size?: number }) => <Line size={size}><path d="m15 18-6-6 6-6" /></Line>;
export const ChevronIcon = ({ size = 14 }: { readonly size?: number }) => <Line size={size}><path d="m9 18 6-6-6-6" /></Line>;
export const SearchIcon = ({ size = 16 }: { readonly size?: number }) => <Line size={size}><circle cx="11" cy="11" r="6.5" /><path d="m20 20-4.2-4.2" /></Line>;
export const SkillIcon = ({ size = 18 }: { readonly size?: number }) => <Line size={size}><path d="M7 3.5h7l4.5 4.5v12.5H7z" /><path d="M14 3.5V8h4.5M10 13h5.5M10 16.5h3.5" /></Line>;
/** App Connections everywhere: three apps and the one being joined to them. */
export const AppsIcon = ({ size = 16 }: { readonly size?: number }) => (
  <Line size={size}>
    <rect x="4" y="4" width="6.5" height="6.5" rx="1.75" />
    <rect x="13.5" y="4" width="6.5" height="6.5" rx="1.75" />
    <rect x="4" y="13.5" width="6.5" height="6.5" rx="1.75" />
    <path d="M16.75 13.75v6M13.75 16.75h6" />
  </Line>
);
