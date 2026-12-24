import type { ReactNode } from "react";

/** Four figures beside each other in a settings card. Space separates them, as in the other settings cards. */
export function StatsGrid({ children }: { children: ReactNode }) {
  return <div className="grid grid-cols-2 sm:grid-cols-4">{children}</div>;
}
