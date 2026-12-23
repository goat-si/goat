// Says that an item for this request is saved on another machine, and offers to run the step there or to send the item once.
// It shows names and places only. The value never comes to this page.
import { useState, useSyncExternalStore } from "react";
import type { MachineRef, RemoteVaultAction } from "@goat2/contracts-rs";
import { threadKeyParts } from "@goat2/client";
import {
  maySendRemoteVaultItem,
  mayUseRemoteVault,
  readRemoteVaultItems,
  remoteVaultFailure,
  type RemoteVaultFailure,
  type RemoteVaultItem,
} from "@goat2/client/remote-vault";
import { Button } from "../components/ui/button";
import type { HostClient } from "../host/client.ts";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";

const FAILURE_KEYS: Readonly<Record<RemoteVaultFailure, WebTranslationKey>> = {
  approve_there: "secret.remoteVault.approveThere",
  item_changed: "secret.remoteVault.itemChanged",
  request_closed: "secret.remoteVault.requestClosed",
  outdated: "secret.remoteVault.outdated",
  unknown: "secret.remoteVault.unknown",
  failed: "secret.remoteVault.failed",
};

interface Target {
  readonly threadId: string;
  readonly requestId: string;
  readonly machine?: MachineRef | undefined;
}

type Notice = { readonly host: string; readonly key: WebTranslationKey; readonly failed: boolean };

/** Resolves once the host says whether it takes remote_vault. An older host never gets the command. */
function hostTakesRemoteVault(client: HostClient, signal: AbortSignal): Promise<boolean> {
  return new Promise((resolve) => {
    if (typeof client.watchHostStatus !== "function") return resolve(false);
    let stop: (() => void) | undefined;
    const finish = (supported: boolean) => {
      resolve(supported);
      queueMicrotask(() => stop?.());
    };
    stop = client.watchHostStatus((status, event) => {
      if (event === "error") finish(false);
      else if (typeof status === "object" && status !== null) {
        finish((status as { readonly remoteVault?: unknown }).remoteVault === true);
      }
    });
    signal.addEventListener("abort", () => finish(false), { once: true });
  });
}

async function run(client: HostClient, target: Target, action: RemoteVaultAction) {
  return client.command({
    type: "remote_vault",
    threadId: target.threadId,
    requestId: target.requestId,
    ...(target.machine ? { machine: target.machine } : {}),
    action,
  });
}

const NO_ITEMS: ReadonlyArray<RemoteVaultItem> = [];

/** Asks the other machines while the banner is on screen, once per showing. */
function lookUpItems(client: HostClient, target: Target, siteOrigin: string) {
  let items = NO_ITEMS;
  return {
    getSnapshot: () => items,
    subscribe: (changed: () => void) => {
      const gone = new AbortController();
      void (async () => {
        if (!(await hostTakesRemoteVault(client, gone.signal)) || gone.signal.aborted) return;
        const reply = await run(client, target, { type: "locate" }).catch(() => null);
        if (!reply?.ok || gone.signal.aborted) return;
        items = readRemoteVaultItems(reply.value, siteOrigin);
        changed();
      })();
      return () => gone.abort();
    },
  };
}

interface BannerProps {
  readonly client: HostClient | null;
  readonly threadId: string;
  readonly requestId: string;
  readonly machine: MachineRef | undefined;
  /** The machine that asked, as the card names it. */
  readonly machineName: string;
  readonly kind: string;
  readonly delivery: string | undefined;
  readonly siteOrigin: string | null;
  readonly disabled: boolean;
}

export function RemoteVaultLocationBanner(props: BannerProps) {
  const { client, siteOrigin, requestId, machine } = props;
  if (!client || siteOrigin === null || !mayUseRemoteVault(props)) return null;
  const threadId = threadKeyParts(props.threadId)?.threadId ?? props.threadId;
  // Another request or site starts over with its own question.
  const key = [machine?.nodeId ?? "", threadId, requestId, siteOrigin].join(" ");
  return <Banner key={key} {...props} client={client} siteOrigin={siteOrigin} threadId={threadId} />;
}

function Banner({
  client,
  threadId,
  requestId,
  machine,
  machineName,
  kind,
  delivery,
  siteOrigin,
  disabled,
}: BannerProps & { readonly client: HostClient; readonly siteOrigin: string }) {
  const t = useWebT();
  const [lookup] = useState(() => lookUpItems(client, { threadId, requestId, machine }, siteOrigin));
  const found = useSyncExternalStore(lookup.subscribe, lookup.getSnapshot);
  const [hidden, setHidden] = useState(false);
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState<Notice | null>(null);
  const items = notice?.failed === false ? NO_ITEMS : found;

  const act = async (item: RemoteVaultItem, action: RemoteVaultAction, done: WebTranslationKey) => {
    if (busy) return;
    setBusy(true);
    setNotice(null);
    const reply = await run(client, { threadId, requestId, machine }, action).catch(() => null);
    setBusy(false);
    const failure = reply?.ok ? null : remoteVaultFailure(reply?.error?.reason ?? "unknown_outcome");
    setNotice({ host: item.host.name, key: failure ? FAILURE_KEYS[failure] : done, failed: failure !== null });
  };

  if (hidden || (items.length === 0 && notice === null)) return null;
  const maySend = maySendRemoteVaultItem({ kind, delivery, siteOrigin });
  return (
    <section aria-label={t("secret.remoteVault.title")} data-remote-vault="" className="flex min-w-0 flex-col gap-2">
      {items.map((item) => (
        <div key={item.host.nodeId + item.itemId} data-remote-vault-item={item.itemId} className="flex min-w-0 flex-col gap-1.5">
          <p className="text-xs text-foreground">
            {t("secret.remoteVault.saved", { host: item.host.name, machine: machineName })}
          </p>
          <p className="min-w-0 truncate text-xs text-muted-foreground">
            <bdi>{item.label}</bdi>
          </p>
          <div className="flex min-w-0 flex-wrap gap-1.5">
            <Button
              type="button"
              size="xs"
              variant="outline"
              data-remote-vault-run=""
              disabled={disabled || busy}
              onClick={() =>
                void act(
                  item,
                  { type: "run_there", vaultHost: item.host, itemId: item.itemId },
                  "secret.remoteVault.runningThere",
                )
              }
            >
              {t("secret.remoteVault.runThere", { host: item.host.name })}
            </Button>
            {maySend ? (
              <Button
                type="button"
                size="xs"
                variant="outline"
                data-remote-vault-send=""
                disabled={disabled || busy}
                onClick={() =>
                  void act(
                    item,
                    {
                      type: "transfer_once",
                      vaultHost: item.host,
                      itemId: item.itemId,
                      canonicalOrigin: item.canonicalOrigin,
                    },
                    "secret.remoteVault.sentOnce",
                  )
                }
              >
                {t("secret.remoteVault.sendOnce", { host: item.host.name })}
              </Button>
            ) : null}
            <Button
              type="button"
              size="xs"
              variant="ghost-muted"
              data-remote-vault-type=""
              onClick={(event) => {
                const form = event.currentTarget.closest("form");
                setHidden(true);
                form?.querySelector<HTMLInputElement>("input:not([disabled])")?.focus();
              }}
            >
              {t("secret.remoteVault.typeHere")}
            </Button>
          </div>
        </div>
      ))}
      {notice ? (
        <p
          role={notice.failed ? "alert" : "status"}
          data-remote-vault-notice={notice.failed ? "failed" : "done"}
          className="text-xs text-foreground"
        >
          {t(notice.key, { host: notice.host, machine: machineName })}
        </p>
      ) : null}
    </section>
  );
}
