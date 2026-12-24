// A session's state as the thread list shows one: a filled dot asks for a person, a ring works, and everything else stays quiet. Color is
// never the only sign, because the state is also written out.
import { cloudState } from "./cloudLifecycle.ts";

export function CloudStateMark({ lifecycle }: { readonly lifecycle: string }) {
  const { tone } = cloudState(lifecycle);
  if (tone === "quiet") return null;
  const look = tone === "needs" ? "bg-(--signal-needs)" : tone === "failed" ? "bg-(--signal-danger)" : "border border-current";
  return <span aria-hidden="true" data-cloud-tone={tone} className={"size-1.5 shrink-0 rounded-full " + look} />;
}
