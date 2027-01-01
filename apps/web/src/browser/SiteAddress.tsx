// An address on one line that never hides the end of its host, because that is where the real site stands:
// accounts.google.com.evil.example belongs to evil.example. The path gives way first, then the start of the host.
function parts(address: string): { readonly site: string; readonly rest: string } {
  try {
    const url = new URL(address);
    if (url.host) return { site: url.protocol + "//" + url.host, rest: url.pathname + url.search + url.hash };
  } catch {
    // Not a whole address, for example only the name of a site.
  }
  return { site: address, rest: "" };
}

export function SiteAddress({ address }: { readonly address: string }) {
  const { site, rest } = parts(address);
  return (
    <span className="flex min-w-0">
      {/* Right to left puts the ellipsis at the start. */}
      <span dir="rtl" data-site-address="" className="min-w-0 truncate">
        <bdi dir="ltr">{site}</bdi>
      </span>
      {rest === "" || rest === "/" ? null : (
        <span className="min-w-0 flex-1 truncate text-muted-foreground">{rest}</span>
      )}
    </span>
  );
}
