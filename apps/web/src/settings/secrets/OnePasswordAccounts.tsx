// Settings > Secrets: the 1Password accounts that op:// references of this machine (or the chosen one) are read from.
import { useId, useState, type FormEvent } from "react";
import type { OnePasswordAccount, SecretProviderTestResult, SecretProviderUse } from "@goat2/contracts-rs";
import { useOptionalHostClient } from "../../host/HostProvider.tsx";
import { useWebT, type WebTranslationKey } from "../../i18n/index.ts";
import { HostErrorText } from "../../i18n/HostErrorText.tsx";
import { INK, MUTED, text } from "../../providers/ui.tsx";
import { accountName } from "../../secrets/OnePasswordReferenceHelp.tsx";
import { useOnePassword, type OnePasswordResult } from "../../secrets/onePasswordStore.ts";
import { useImeSafeFormProps } from "../../ui-state/imeForm.ts";
import {
  CARD_STYLE,
  disabledStyle,
  INPUT_STYLE,
  PRIMARY_BUTTON,
  SECONDARY_BUTTON,
  SUBTLE_BOX_STYLE,
} from "../projects/styles.tsx";

const TEST_KEYS: Readonly<Record<string, WebTranslationKey>> = {
  ok: "settings.onePassword.test.ok",
  cli_missing: "settings.onePassword.test.cliMissing",
  signed_out: "settings.onePassword.test.signedOut",
  vault_not_found: "settings.onePassword.test.vaultNotFound",
  timed_out: "settings.onePassword.test.timedOut",
  busy: "settings.onePassword.test.busy",
};

const ERROR_KEYS: Readonly<Record<string, WebTranslationKey>> = {
  invalid_id: "settings.onePassword.error.id",
  invalid_label: "settings.onePassword.error.label",
  invalid_account: "settings.onePassword.error.account",
  invalid_vault: "settings.onePassword.error.vault",
  name_taken: "settings.onePassword.error.nameTaken",
  accounts_changed: "settings.onePassword.error.changed",
  accounts_damaged: "settings.onePassword.error.damaged",
};

const USE_KEYS: Readonly<Record<string, WebTranslationKey>> = {
  project: "settings.onePassword.use.project",
  mcp_server: "settings.onePassword.use.mcpServer",
};

const ACTIONS = { alignItems: "center", display: "flex", flexWrap: "wrap", gap: 8 } as const;
const COLUMN = { display: "flex", flexDirection: "column", gap: 4, minWidth: 0 } as const;
const NOTE = { ...text(12, MUTED), margin: 0, maxWidth: "65ch" } as const;

type Fields = Record<"id" | "label" | "account" | "vault", string>;
const FIELDS: ReadonlyArray<readonly [keyof Fields, WebTranslationKey, WebTranslationKey]> = [
  ["account", "settings.onePassword.field.account", "settings.onePassword.field.accountHint"],
  ["label", "settings.onePassword.field.label", "settings.onePassword.field.labelHint"],
  ["vault", "settings.onePassword.field.vault", "settings.onePassword.field.vaultHint"],
  ["id", "settings.onePassword.field.id", "settings.onePassword.field.idHint"],
];

function AccountForm({
  account,
  pending,
  error,
  onSave,
  onCancel,
}: {
  readonly account: OnePasswordAccount | null;
  readonly pending: boolean;
  readonly error: string | null;
  readonly onSave: (account: OnePasswordAccount) => void;
  readonly onCancel: () => void;
}) {
  const t = useWebT();
  const formId = useId();
  const imeForm = useImeSafeFormProps({});
  const [fields, setFields] = useState<Fields>({
    id: account?.id ?? "1password",
    label: account?.label ?? "",
    account: account?.account ?? "",
    vault: account?.vault ?? "",
  });
  const ready = fields.id.trim() !== "" && fields.account.trim() !== "" && !pending;
  const submit = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (!ready) return;
    const label = fields.label.trim();
    const vault = fields.vault.trim();
    onSave({
      id: fields.id.trim(),
      account: fields.account.trim(),
      ...(label ? { label } : {}),
      ...(vault ? { vault } : {}),
    });
  };
  return (
    <form {...imeForm} data-one-password-form="" onSubmit={submit} style={{ ...SUBTLE_BOX_STYLE, gap: 12, padding: 14 }}>
      {FIELDS.filter(([field]) => field !== "id" || account === null).map(([field, label, hint]) => (
        <div key={field} style={COLUMN}>
          <label htmlFor={formId + field} style={text(12, INK, 500)}>
            {t(label)}
          </label>
          <input
            id={formId + field}
            value={fields[field]}
            autoComplete="off"
            autoCapitalize="off"
            spellCheck={false}
            aria-describedby={formId + field + "-hint"}
            onChange={(event) => {
              const { value } = event.currentTarget;
              setFields((prev) => ({ ...prev, [field]: value }));
            }}
            style={{ ...INPUT_STYLE, width: "100%" }}
          />
          <p id={formId + field + "-hint"} style={NOTE}>
            {t(hint)}
          </p>
        </div>
      ))}
      {error ? (
        <p role="alert" style={{ ...NOTE, color: "var(--goat2-danger)" }}>
          {error}
        </p>
      ) : null}
      <div style={ACTIONS}>
        <button type="submit" disabled={!ready} style={{ ...PRIMARY_BUTTON, ...disabledStyle(!ready) }}>
          {t(pending ? "settings.onePassword.saving" : "settings.onePassword.save")}
        </button>
        <button type="button" onClick={onCancel} style={SECONDARY_BUTTON}>
          {t("settings.onePassword.cancel")}
        </button>
      </div>
    </form>
  );
}

function Uses({ uses }: { readonly uses: readonly SecretProviderUse[] }) {
  const t = useWebT();
  if (uses.length === 0) return <p style={NOTE}>{t("settings.onePassword.use.none")}</p>;
  return (
    <ul data-one-password-uses="" style={{ ...text(12, INK), listStyle: "none", margin: 0, padding: 0 }}>
      {uses.map((use) => (
        <li key={use.kind + ":" + use.name}>
          <span style={{ color: MUTED }}>{t(USE_KEYS[use.kind] ?? "settings.onePassword.use.other")}</span> {use.name}
        </li>
      ))}
    </ul>
  );
}

type Panel =
  | { readonly kind: "test"; readonly result: SecretProviderTestResult | null }
  | { readonly kind: "uses" | "remove"; readonly uses: readonly SecretProviderUse[] }
  | { readonly kind: "error"; readonly message: string };

export function OnePasswordAccounts() {
  const t = useWebT();
  const client = useOptionalHostClient();
  const { kind, accounts, revision, message, send } = useOnePassword(client);
  const [form, setForm] = useState<{ readonly account: OnePasswordAccount | null } | null>(null);
  const [formError, setFormError] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [panels, setPanels] = useState<Readonly<Record<string, Panel | undefined>>>({});
  if (kind === "hidden") return null;

  const explain = (result: Extract<OnePasswordResult, { ok: false }>): string => {
    const key = ERROR_KEYS[result.reason];
    return key ? t(key) : (result.message ?? t("settings.onePassword.error.other"));
  };
  const show = (id: string, panel: Panel | undefined) => setPanels((prev) => ({ ...prev, [id]: panel }));
  const run = async (id: string, request: Parameters<typeof send>[0]): Promise<OnePasswordResult> => {
    setBusy(id);
    const result = await send(request);
    setBusy(null);
    // The next edit has to start from the list that is there now.
    if (!result.ok && result.reason === "accounts_changed") await send({ op: "list" });
    return result;
  };

  const save = async (account: OnePasswordAccount) => {
    setFormError(null);
    if (form?.account === null && accounts.some((item) => item.id === account.id)) {
      setFormError(t("settings.onePassword.error.nameTaken"));
      return;
    }
    const result = await run("form", { op: "set", account, revision });
    if (!result.ok) {
      setFormError(explain(result));
      return;
    }
    show(account.id, undefined);
    setForm(null);
  };
  const test = async (id: string) => {
    show(id, { kind: "test", result: null });
    const result = await run(id, { op: "test", id });
    show(id, result.ok ? { kind: "test", result: result.reply.test ?? "failed" } : { kind: "error", message: explain(result) });
  };
  const whereUsed = async (id: string) => {
    const result = await run(id, { op: "where_used", id });
    show(id, result.ok ? { kind: "uses", uses: result.reply.uses ?? [] } : { kind: "error", message: explain(result) });
  };
  const remove = async (id: string) => {
    const result = await run(id, { op: "remove", id, revision, inUseConfirmed: true });
    show(id, result.ok ? undefined : { kind: "error", message: explain(result) });
  };
  const askRemove = async (id: string) => {
    const result = await run(id, { op: "where_used", id });
    show(id, result.ok ? { kind: "remove", uses: result.reply.uses ?? [] } : { kind: "error", message: explain(result) });
  };

  return (
    <section data-one-password-accounts="" aria-label={t("settings.onePassword.title")} style={CARD_STYLE}>
      <header style={{ ...ACTIONS, alignItems: "flex-start", flexWrap: "nowrap", justifyContent: "space-between" }}>
        <div style={COLUMN}>
          <h2 style={{ ...text(14, INK, 600), margin: 0 }}>{t("settings.onePassword.title")}</h2>
          <p style={NOTE}>{t("settings.onePassword.subtitle")}</p>
        </div>
        {kind === "ready" && form === null ? (
          <button
            type="button"
            onClick={() => {
              setFormError(null);
              setForm({ account: null });
            }}
            style={SECONDARY_BUTTON}
          >
            {t("settings.onePassword.add")}
          </button>
        ) : null}
      </header>
      {kind === "loading" ? <p role="status" style={NOTE}>{t("settings.onePassword.loading")}</p> : null}
      {kind === "error" ? (
        <div role="alert" style={{ ...ACTIONS, justifyContent: "space-between" }}>
          <p style={NOTE}>{message ?? t("settings.onePassword.error.other")}</p>
          <button type="button" onClick={() => void send({ op: "list" })} style={SECONDARY_BUTTON}>
            {t("settings.onePassword.retry")}
          </button>
        </div>
      ) : null}
      {form?.account === null ? (
        <AccountForm account={null} pending={busy === "form"} error={formError} onSave={(next) => void save(next)} onCancel={() => setForm(null)} />
      ) : null}
      {kind === "ready" && accounts.length === 0 && form === null ? <p style={NOTE}>{t("settings.onePassword.empty")}</p> : null}
      {accounts.map((account) => {
        const panel = panels[account.id];
        const waiting = busy !== null;
        const action = { disabled: waiting, style: { ...SECONDARY_BUTTON, ...disabledStyle(waiting) } };
        if (form?.account?.id === account.id) {
          return (
            <AccountForm key={account.id} account={account} pending={busy === "form"} error={formError} onSave={(next) => void save(next)} onCancel={() => setForm(null)} />
          );
        }
        return (
          <article key={account.id} data-one-password-account={account.id} aria-label={accountName(account)} style={SUBTLE_BOX_STYLE}>
            <div style={{ ...ACTIONS, justifyContent: "space-between" }}>
              <div style={COLUMN}>
                <span style={text(13, INK, 500)}>{accountName(account)}</span>
                <span style={{ ...text(12, MUTED), overflowWrap: "anywhere" }}>
                  {account.vault ? account.account + " · " + account.vault : account.account}
                </span>
              </div>
              <div style={ACTIONS}>
                <button type="button" {...action} onClick={() => void test(account.id)}>
                  {t("settings.onePassword.testAction")}
                </button>
                <button type="button" {...action} onClick={() => void whereUsed(account.id)}>
                  {t("settings.onePassword.whereUsed")}
                </button>
                <button
                  type="button"
                  {...action}
                  onClick={() => {
                    setFormError(null);
                    setForm({ account });
                  }}
                >
                  {t("settings.onePassword.edit")}
                </button>
                <button type="button" {...action} onClick={() => void askRemove(account.id)}>
                  {t("settings.onePassword.remove")}
                </button>
              </div>
            </div>
            {panel?.kind === "test" ? (
              <p role="status" data-one-password-test={panel.result ?? "running"} style={NOTE}>
                {t(panel.result === null ? "settings.onePassword.test.running" : (TEST_KEYS[panel.result] ?? "settings.onePassword.test.failed"))}
              </p>
            ) : null}
            {panel?.kind === "uses" ? <Uses uses={panel.uses} /> : null}
            {panel?.kind === "error" ? (
              <p role="alert" style={{ ...NOTE, color: "var(--goat2-danger)" }}>
                <HostErrorText message={panel.message} />
              </p>
            ) : null}
            {panel?.kind === "remove" ? (
              <div data-one-password-remove="" style={{ ...COLUMN, gap: 8 }}>
                <p style={{ ...text(12, INK), margin: 0 }}>{t("settings.onePassword.removeQuestion", { name: accountName(account) })}</p>
                {panel.uses.length > 0 ? (
                  <>
                    <Uses uses={panel.uses} />
                    <p style={NOTE}>{t("settings.onePassword.removeInUse")}</p>
                  </>
                ) : null}
                <div style={ACTIONS}>
                  <button type="button" {...action} onClick={() => void remove(account.id)}>
                    {t("settings.onePassword.removeConfirm")}
                  </button>
                  <button type="button" onClick={() => show(account.id, undefined)} style={SECONDARY_BUTTON}>
                    {t("settings.onePassword.cancel")}
                  </button>
                </div>
              </div>
            ) : null}
          </article>
        );
      })}
    </section>
  );
}
