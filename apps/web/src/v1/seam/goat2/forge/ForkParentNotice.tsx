import { useEffect, useState } from "react";
import { useWebT } from "../../../../i18n";
import { Checkbox } from "../../../components/ui/checkbox";

import type { ForkParentReader } from "./forkParentTypes";

export function ForkParentNotice({ cwd, threadId, load, targetParent = false, onTargetParent, onParentRemote }: {
  cwd: string; threadId: string | null; load: ForkParentReader; targetParent?: boolean;
  onTargetParent?: ((value: boolean) => void) | undefined; onParentRemote?: ((remote: string | null) => void) | undefined;
}) {
  const t = useWebT();
  const [held, setHeld] = useState<{ cwd: string; threadId: string | null; load: ForkParentReader; parent: string | null; remote: string | null; failed: boolean } | null>(null);
  // ratchet-allow react-effect-hooks -- read parent metadata only while this scoped picker is open
  useEffect(() => {
    let live = true;
    void load({ cwd, ...(threadId ? { threadId } : {}) }).then(
      (result) => { if (live) { const remote = result.parentRemote ?? null; setHeld({ cwd, threadId, load, parent: result.parent, remote, failed: false }); onParentRemote?.(remote); } },
      () => { if (live) { setHeld({ cwd, threadId, load, parent: null, remote: null, failed: true }); onParentRemote?.(null); } },
    );
    return () => { live = false; };
  }, [cwd, threadId, load, onParentRemote]);
  if (!held || held.cwd !== cwd || held.threadId !== threadId || held.load !== load) return null;
  if (held.failed) return <p className="text-xs text-muted-foreground">{t("forge.forkParentUnavailable")}</p>;
  if (!held.parent) return null;
  return <div className="space-y-1"><p className="text-xs text-muted-foreground">{t("forge.forkParent", { repository: held.parent })}</p>
    {onTargetParent && held.remote ? <label className="flex items-center gap-2 text-sm"><Checkbox checked={targetParent} onCheckedChange={onTargetParent} aria-label={t("forge.forkCreateInParent", { repository: held.parent })} /><span>{t("forge.forkCreateInParent", { repository: held.parent })}</span></label> : null}
    {onTargetParent && !held.remote ? <p className="text-xs text-muted-foreground">{t("forge.forkParentRemoteMissing")}</p> : null}
  </div>;
}
