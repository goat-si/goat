// Media Studio: a library item's capability URL as something an <img>/<video> can load. On the desktop and local web
// it is the host's own HTTP origin; on the hosted web it is a same-origin blob fetched over the Pen session.
import { useEffect, useState } from "react";
import { fetchHostedAssetBlobUrl, isHostedWeb } from "../hosted/hostedHttp.ts";
import { resolveMediaFileUrl } from "./api.ts";

export function useMediaFileSrc(relative: string | null | undefined): string | null {
  const hosted = isHostedWeb();
  const direct = hosted ? null : resolveMediaFileUrl(relative);
  const [blob, setBlob] = useState<{ readonly key: string; readonly url: string | null } | null>(null);
  // ratchet-allow react-effect-hooks -- the hosted web loads the file over the Pen session into a blob URL.
  useEffect(() => {
    if (!hosted || !relative) return;
    let alive = true;
    void fetchHostedAssetBlobUrl(relative).then((url) => {
      if (alive) setBlob({ key: relative, url });
    });
    return () => {
      alive = false;
    };
  }, [hosted, relative]);
  if (!hosted) return direct;
  return blob && blob.key === relative ? blob.url : null;
}
