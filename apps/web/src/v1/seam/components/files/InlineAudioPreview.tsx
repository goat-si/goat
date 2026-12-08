// Seam (lane F / Wave 6-W5): replaces v1 apps/web/src/components/files/InlineAudioPreview.tsx @916b5ccc1b2.
// Renders a sandboxed HTML5 <audio controls preload="metadata"> preview card with strict URL scheme
// sanitization (allowing only blob:, data:audio/*, http:, https:, or relative / host asset paths)
// and clean loading/unavailable fallback UI.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { useWebT } from "../../../../i18n/index";
import type { AssetResource, EnvironmentId } from "@goat/contracts";
import { useCallback, useEffect, useRef, useState } from "react";
import { RotateCwIcon, TriangleAlertIcon, VolumeIcon } from "../../../components/solar";
import { useAssetUrlRefresh, useAssetUrlState } from "../../assets/assetUrls.ts";
import { sanitizeMediaUrl } from "../../goat2/timeline/assetUrl.ts";
import { HintTooltip } from "../../goat2/HintTooltip.tsx";

export function InlineAudioPreview(props: {
  readonly name: string;
  readonly environmentId?: EnvironmentId;
  readonly resource?: AssetResource;
  readonly src?: string;
  readonly copyMarkdown?: string;
  readonly onOpen?: () => void;
}) {
  const t = useWebT();
  const containerRef = useRef<HTMLSpanElement>(null);
  // Without IntersectionObserver (e.g. unit tests) or when a direct src is given, resolve immediately.
  const [visible, setVisible] = useState(
    () => !props.resource || typeof IntersectionObserver === "undefined",
  );
  const [failedSrc, setFailedSrc] = useState<string | null>(null);
  const [retrying, setRetrying] = useState(false);

  useEffect(() => {
    if (visible || !props.resource) return;
    const element = containerRef.current;
    if (!element || typeof IntersectionObserver === "undefined") {
      setVisible(true);
      return;
    }
    const observer = new IntersectionObserver((entries) => {
      if (entries.some((entry) => entry.isIntersecting)) {
        setVisible(true);
        observer.disconnect();
      }
    });
    observer.observe(element);
    return () => observer.disconnect();
  }, [visible, props.resource]);

  const asset = useAssetUrlState(
    visible ? (props.environmentId ?? null) : null,
    visible ? (props.resource ?? null) : null,
  );
  const refreshAsset = useAssetUrlRefresh(
    props.environmentId ?? null,
    props.resource ?? null,
  );

  const rawSrc = visible
    ? asset._tag === "Success"
      ? asset.url
      : (props.src ?? null)
    : null;
  const safeSrc = sanitizeMediaUrl(rawSrc, "audio");
  const isLoading =
    Boolean(props.resource) && (!visible || asset._tag === "Loading") && safeSrc === null;
  const loadFailed = safeSrc !== null && failedSrc === safeSrc;
  const unavailable = !isLoading && (safeSrc === null || loadFailed);

  const handleRetry = useCallback(() => {
    if (retrying) return;
    if (!props.resource) {
      setFailedSrc(null);
      return;
    }
    setRetrying(true);
    void refreshAsset()
      .then((nextUrl) => {
        if (nextUrl) setFailedSrc(null);
      })
      .finally(() => setRetrying(false));
  }, [props.resource, refreshAsset, retrying]);

  return (
    <span
      ref={containerRef}
      data-inline-audio-preview=""
      data-audio-state={isLoading ? "loading" : unavailable ? "unavailable" : "ready"}
      data-markdown-copy={props.copyMarkdown}
      className="my-1 flex w-full max-w-md flex-col gap-1.5 rounded-lg border border-border/70 bg-card/60 px-3 py-2 text-xs text-foreground"
    >
      <span className="flex min-w-0 items-center justify-between gap-2">
        <span className="flex min-w-0 items-center gap-1.5 font-medium">
          <VolumeIcon aria-hidden="true" className="size-3.5 shrink-0 text-muted-foreground" />
          <HintTooltip label={props.name}>
            <span className="truncate">
              {props.name}
            </span>
          </HintTooltip>
        </span>
        {props.onOpen ? (
          <button
            type="button"
            onClick={props.onOpen}
            className="shrink-0 cursor-pointer rounded-sm text-2xs font-medium text-muted-foreground underline-offset-2 transition-colors hover:text-foreground hover:underline focus-visible:outline-2 focus-visible:outline-ring"
          >
            {t("inbox.open")}
          </button>
        ) : null}
      </span>

      {isLoading ? (
        <span className="text-2xs text-muted-foreground">{t("files.loadingAudio")}</span>
      ) : unavailable ? (
        <span className="flex items-center justify-between gap-2 text-2xs text-muted-foreground">
          <span className="inline-flex min-w-0 items-center gap-1.5">
            <TriangleAlertIcon aria-hidden="true" className="size-3.5 shrink-0 text-destructive" />
            <span className="truncate">{t("files.audioUnavailable")}</span>
          </span>
          {(props.resource || loadFailed) ? (
            <button
              type="button"
              disabled={retrying}
              onClick={handleRetry}
              className="inline-flex shrink-0 cursor-pointer items-center gap-1 rounded-sm text-2xs font-medium text-foreground underline-offset-2 hover:underline disabled:opacity-50 focus-visible:outline-2 focus-visible:outline-ring"
            >
              <RotateCwIcon aria-hidden="true" className="size-3" />
              <span>{retrying ? t("search.retrying") : t("status.action.retry")}</span>
            </button>
          ) : null}
        </span>
      ) : (
        <audio
          controls
          preload="metadata"
          src={safeSrc!}
          aria-label={props.name}
          className="h-8 w-full min-w-[12rem]"
          onError={() => setFailedSrc(safeSrc)}
        />
      )}
    </span>
  );
}
