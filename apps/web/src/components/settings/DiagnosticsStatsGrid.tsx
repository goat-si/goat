import type { ReactNode } from "react";

export function StatsGrid({ children }: { children: ReactNode }) {
  return <div className="grid grid-cols-2 sm:grid-cols-4">{children}</div>;
}
