import { useEffect, useState } from "react";
import { useWebT } from "../../../../i18n";

export type ForkParentReader = (input: { cwd: string; threadId?: string }) => Promise<{ repository: string; parent: string | null }>;

export function ForkParentNotice({ cwd, threadId, load }: { cwd: string; threadId: string | null; load: ForkParentReader }) {
  const t = useWebT();
  const [held, setHeld] = useState<{ cwd: string; threadId: string | null; load: ForkParentReader; parent: string | null; failed: boolean } | null>(null);
  // ratchet-allow react-effect-hooks -- read parent metadata only while this scoped picker is open
  useEffect(() => {
    let live = true;
    void load({ cwd, ...(threadId ? { threadId } : {}) }).then(
      (result) => { if (live) setHeld({ cwd, threadId, load, parent: result.parent, failed: false }); },
      () => { if (live) setHeld({ cwd, threadId, load, parent: null, failed: true }); },
    );
    return () => { live = false; };
  }, [cwd, threadId, load]);
  if (!held || held.cwd !== cwd || held.threadId !== threadId || held.load !== load) return null;
  if (held.failed) return <p className="text-xs text-muted-foreground">{t("forge.forkParentUnavailable")}</p>;
  return held.parent ? <p className="text-xs text-muted-foreground">{t("forge.forkParent", { repository: held.parent })}</p> : null;
}
