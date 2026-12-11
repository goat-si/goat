// Mobile hook minting private capability URLs (`/api/assets/{token}/surface-icon.png`) for
// cached surface tool icons (site favicons & desktop app icons) over direct HTTP or Pen 2 tunnel.
import { useAtomValue } from "@effect/atom-react";
import type { EnvironmentId } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import { AsyncResult, Atom } from "effect/reactivity";
import {
  extractPenRequestPath,
  fetchPenAssetToCache,
  isPenHttpUrl,
  isPenTarget,
  peekPenMediaStreamUrl,
} from "../connection/penHttpTunnel";
import { connectionAtomRuntime } from "../connection/runtime";
import { environmentSession, usePreparedConnection } from "./session";

const GOAT2_SURFACE_ICON_URL_METHOD = "goat2.surfaceIconUrl" as const;
const SURFACE_ICON_HASH_RE = /^[0-9a-f]{64}$/u;

type SurfaceIconUrlResult =
  | { readonly status: "ok"; readonly relativeUrl: string; readonly expiresAt: number }
  | { readonly status: "unavailable" };

type SurfaceIconClient = {
  readonly [GOAT2_SURFACE_ICON_URL_METHOD]?: (input: {
    readonly iconHash: string;
  }) => Effect.Effect<SurfaceIconUrlResult, unknown>;
};

const EMPTY_SURFACE_ICON_ATOM = Atom.make(
  AsyncResult.initial<SurfaceIconUrlResult, never>(false),
).pipe(Atom.withLabel("mobile:surface-icon:empty"));

const EMPTY_PEN_FILE_ATOM = Atom.make(AsyncResult.initial<string, unknown>(false)).pipe(
  Atom.withLabel("mobile:surface-icon:pen:empty"),
);

const surfaceIconMintAtom = Atom.family((key: string) => {
  const [environmentId, iconHash] = JSON.parse(key) as [EnvironmentId, string];
  return connectionAtomRuntime
    .atom((get) => {
      const session = get(environmentSession.transportSessionValueAtom(environmentId));
      if (session._tag !== "Some") {
        return Effect.succeed<SurfaceIconUrlResult>({ status: "unavailable" });
      }
      const method = (session.value.client as unknown as SurfaceIconClient)[
        GOAT2_SURFACE_ICON_URL_METHOD
      ];
      if (typeof method !== "function") {
        return Effect.succeed<SurfaceIconUrlResult>({ status: "unavailable" });
      }
      return method({ iconHash }).pipe(
        Effect.catch(() => Effect.succeed<SurfaceIconUrlResult>({ status: "unavailable" })),
      );
    })
    .pipe(Atom.setIdleTTL(15 * 60_000), Atom.withLabel("mobile:goat2-surface-icon-mint"));
});

const surfaceIconPenFileAtom = Atom.family((key: string) => {
  const [environmentId, relativeUrl] = JSON.parse(key) as [EnvironmentId, string];
  return connectionAtomRuntime
    .atom((get) => {
      const prepared = get(environmentSession.preparedConnectionValueAtom(environmentId));
      if (prepared._tag !== "Some" || !isPenTarget(prepared.value.target)) {
        return Effect.fail(new Error("pen target unavailable"));
      }
      const target = prepared.value.target;
      return Effect.tryPromise({
        try: () =>
          fetchPenAssetToCache({
            target,
            relativeUrl,
            priority: "normal",
            mediaKind: "image",
          }),
        catch: (cause) => cause,
      });
    })
    .pipe(Atom.setIdleTTL(15 * 60_000), Atom.withLabel("mobile:goat2-surface-icon-pen"));
});

function resolveHttpUrl(relativeUrl: string, httpBaseUrl: string | null): string | null {
  const trimmed = relativeUrl.trim();
  if (!trimmed) return null;
  if (trimmed.startsWith("data:image/png;base64,")) return trimmed;
  if (!httpBaseUrl) return null;
  try {
    const resolved = new URL(trimmed, httpBaseUrl);
    return resolved.protocol === "http:" || resolved.protocol === "https:"
      ? resolved.toString()
      : null;
  } catch {
    return null;
  }
}

export function useSurfaceIconUrl(
  environmentId: EnvironmentId | null | undefined,
  iconHash: string | null | undefined,
): string | null {
  const validHash = iconHash && SURFACE_ICON_HASH_RE.test(iconHash) ? iconHash : null;
  const preparedConnection = usePreparedConnection(environmentId ?? null);
  const minted = useAtomValue(
    environmentId && validHash
      ? surfaceIconMintAtom(JSON.stringify([environmentId, validHash]))
      : EMPTY_SURFACE_ICON_ATOM,
  );

  const relativeUrl =
    minted._tag === "Success" && minted.value.status === "ok" ? minted.value.relativeUrl : null;
  const resolved =
    relativeUrl !== null
      ? resolveHttpUrl(
          relativeUrl,
          preparedConnection._tag === "Some" ? preparedConnection.value.httpBaseUrl : null,
        )
      : null;

  const penTarget =
    preparedConnection._tag === "Some" && isPenTarget(preparedConnection.value.target)
      ? preparedConnection.value.target
      : null;
  const needsPen =
    resolved !== null &&
    !resolved.startsWith("data:") &&
    (isPenHttpUrl(resolved) || penTarget !== null);
  const penPath = needsPen ? extractPenRequestPath(resolved) : null;

  const penFile = useAtomValue(
    needsPen && environmentId && penPath
      ? surfaceIconPenFileAtom(JSON.stringify([environmentId, penPath]))
      : EMPTY_PEN_FILE_ATOM,
  );

  if (!resolved) return null;
  if (!needsPen) return resolved;
  if (penTarget === null || penPath === null) return null;
  if (penFile._tag === "Success") return penFile.value;
  return peekPenMediaStreamUrl(penTarget, penPath);
}
