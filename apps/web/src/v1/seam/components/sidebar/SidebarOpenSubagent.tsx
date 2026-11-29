// Seam (lane F, wp8 / thread sidebar): replaces v1 apps/web/src/components/sidebar/SidebarOpenSubagent.tsx @916b5cc. GOAT 2 children are threads of their own (folded under their launcher, structure/72), never an open subagent inside the parent row, so the row's openSubagent is always null and this draws nothing.
// Listed in docs/PROVENANCE.md (v1 bridge table).
export function SidebarOpenSubagent(_props: Record<string, unknown>): null {
  return null;
}
