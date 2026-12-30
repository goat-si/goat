export function RailBadge({ count }: { readonly count: number }) {
  return (
    <div data-rail-count={count > 9 ? "wide" : ""} style={{ backgroundColor: "var(--signal-needs)", color: "var(--surface-well)" }}>
      {count > 99 ? "99+" : count}
    </div>
  );
}
