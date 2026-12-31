// @vitest-environment jsdom
import * as fs from "node:fs";
import * as path from "node:path";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "../i18n/index.ts";
import {
  MASKED_SECRET_DISPLAY,
  SETTINGS_SECRETS_PATH,
  SecretsSettingsMain,
  SecretsSettingsPage,
  createHostSecretsStore,
  validateSecretName,
  type CreateSecretInput,
  type RotateSecretInput,
  type SecretEntry,
  type SecretsListResult,
  type SecretsMutationResult,
  type SecretsStorePort,
} from "./SecretsSettingsPage.tsx";
import { ForgetSecretValueOnFailure } from "./secrets/forgetOnFailure.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
  document.body.innerHTML = "";
  document.documentElement.lang = "en";
  setWebLocaleForTest(null);
  vi.restoreAllMocks();
});

function setNativeValue(element: HTMLInputElement | HTMLSelectElement | HTMLTextAreaElement, value: string): void {
  Object.getOwnPropertyDescriptor(Object.getPrototypeOf(element), "value")?.set?.call(element, value);
  element.dispatchEvent(new Event("input", { bubbles: true }));
  element.dispatchEvent(new Event("change", { bubbles: true }));
}

async function flush(): Promise<void> {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
  });
}

function makeSecret(overrides: Partial<SecretEntry> & { readonly id: string; readonly name: string }): SecretEntry {
  return {
    scope: "global", domain: "api.example.com", projectTitle: null, description: null,
    source: "local_vault", providerHint: null, createdAt: "2026-12-01T08:00:00.000Z", rotatedAt: null, lastUsedAt: null,
    ...overrides,
  };
}

function makeMemoryStore(initial: readonly SecretEntry[], overrides?: Partial<SecretsStorePort>) {
  let entries = [...initial];
  const listSpy = vi.fn(async (): Promise<SecretsListResult> => ({ ok: true, secrets: [...entries] }));
  const createSpy = vi.fn(async (input: CreateSecretInput): Promise<SecretsMutationResult<SecretEntry>> => {
    const created = makeSecret({
      id: `sec-${entries.length + 1}`, name: input.name, scope: input.scope,
      domain: input.domain ?? null, description: input.description ?? null, createdAt: "2026-12-01T12:00:00.000Z",
    });
    entries = [created, ...entries];
    return { ok: true, entry: created };
  });
  const rotateSpy = vi.fn(async (input: RotateSecretInput): Promise<SecretsMutationResult<SecretEntry>> => {
    const existing = entries.find((item) => item.id === input.id);
    if (!existing) return { ok: false, message: "Not found" };
    const updated: SecretEntry = { ...existing, rotatedAt: "2026-12-01T15:30:00.000Z" };
    entries = entries.map((item) => (item.id === input.id ? updated : item));
    return { ok: true, entry: updated };
  });
  const revokeSpy = vi.fn(async (id: string): Promise<SecretsMutationResult> => {
    entries = entries.filter((item) => item.id !== id);
    return { ok: true };
  });
  const store: SecretsStorePort = {
    listSecrets: overrides?.listSecrets ?? listSpy,
    createSecret: overrides?.createSecret ?? createSpy,
    rotateSecret: overrides?.rotateSecret ?? rotateSpy,
    revokeSecret: overrides?.revokeSecret ?? revokeSpy,
    updateSecret: overrides?.updateSecret ?? vi.fn(),
  };
  return { store, listSpy, createSpy, rotateSpy, revokeSpy };
}

async function renderSecretsPage(store?: SecretsStorePort, remote = false): Promise<{ readonly container: HTMLDivElement; readonly root: Root }> {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => { root.render(<ForgetSecretValueOnFailure.Provider value={remote}><SecretsSettingsMain {...(store ? { store } : {})} /></ForgetSecretValueOnFailure.Provider>); });
  cleanups.push(() => { act(() => root.unmount()); container.remove(); });
  await flush();
  return { container, root };
}

const findButton = (container: HTMLElement, label: string) =>
  [...container.querySelectorAll<HTMLButtonElement>("button")].find((btn) => btn.textContent?.trim() === label);

const clickButton = async (container: HTMLElement, label: string) => {
  await act(async () => { findButton(container, label)?.click(); });
};

const isEventPrevented = (el: HTMLElement | null, type: string) => {
  const ev = new Event(type, { bubbles: true, cancelable: true });
  el?.dispatchEvent(ev);
  return ev.defaultPrevented;
};

function makeHostClient(opts: {
  command?: ReturnType<typeof vi.fn>;
  hostStatus?: Record<string, unknown>;
}) {
  const command = opts.command ?? vi.fn();
  return {
    getSnapshot: () => ({ connection: "open" as const }),
    ...(opts.hostStatus
      ? {
          watchHostStatus: (cb: (status: Record<string, unknown> | null) => void) => {
            cb(opts.hostStatus!);
            return () => {};
          },
        }
      : {}),
    command,
  } as never;
}

describe("SecretsSettingsPage", () => {
  it("exports path constant, alias, and host-matching secret name validator", () => {
    expect(SETTINGS_SECRETS_PATH).toBe("/settings/secrets");
    expect(SecretsSettingsPage).toBe(SecretsSettingsMain);
    expect(validateSecretName("deploy-token")).toBeNull();
    expect(validateSecretName("")).toBe("empty");
    expect(validateSecretName("bad/name")).toBe("path_separator");
    expect(validateSecretName("bad\\name")).toBe("path_separator");
    expect(validateSecretName("..")).toBe("reserved_segment");
    expect(validateSecretName("bad\0name")).toBe("control_char");
  });

  it("renders loading skeleton while fetching and transitions to empty state with Add secret CTA", async () => {
    let resolveList: ((result: SecretsListResult) => void) | null = null;
    const store: SecretsStorePort = {
      listSecrets: () => new Promise((resolve) => { resolveList = resolve; }),
      createSecret: vi.fn(), rotateSecret: vi.fn(), revokeSecret: vi.fn(), updateSecret: vi.fn(),
    };
    const { container } = await renderSecretsPage(store);
    expect(container.querySelector('[role="status"]')?.textContent).toContain("Loading secrets");

    await act(async () => { resolveList?.({ ok: true, secrets: [] }); });
    await flush();

    expect(container.textContent).toContain("No secrets stored yet");
    const addButtons = [...container.querySelectorAll<HTMLButtonElement>("button")].filter((b) => b.textContent?.trim() === "Add secret");
    expect(addButtons.length).toBeGreaterThanOrEqual(2);
    await act(async () => { addButtons.at(-1)?.click(); });
    expect(container.querySelector('input[name="secretName"]')).not.toBeNull();
  });

  it("surfaces error state with working retry action and honest disconnected state without host", async () => {
    const { container: noHostContainer } = await renderSecretsPage();
    expect(noHostContainer.querySelector('[role="alert"]')?.textContent).toContain("Host not connected");

    let attempt = 0;
    const listSecrets = vi.fn(async (): Promise<SecretsListResult> =>
      ++attempt === 1
        ? { ok: false, kind: "error", message: "Vault locked on host." }
        : { ok: true, secrets: [makeSecret({ id: "s1", name: "release-key", domain: "releases.example.com" })] },
    );
    const { container } = await renderSecretsPage(makeMemoryStore([], { listSecrets }).store);
    expect(container.querySelector('[role="alert"]')?.textContent).toContain("Vault locked on host.");
    expect(findButton(container, "Try again")).toBeDefined();

    await clickButton(container, "Try again");
    await flush();
    expect(listSecrets).toHaveBeenCalledTimes(2);
    expect(container.textContent).toContain("release-key");
  });

  it("groups secrets by what they are and filters them by site and name", async () => {
    const { store } = makeMemoryStore([
      makeSecret({ id: "s1", name: "plain", domain: "hooks.example.org" }),
      makeSecret({ id: "s2", name: "shop", itemKind: "login", hasTotp: true }),
      makeSecret({ id: "s3", name: "codes", itemKind: "totp_only" }),
      makeSecret({ id: "s4", name: "visa", itemKind: "payment_card" }),
      makeSecret({ id: "s5", name: "key", itemKind: "api_key", allowedHosts: ["eu.example.net"] }),
      makeSecret({ id: "s6", name: "from-a-newer-host", itemKind: "passkey", scope: "webhook" }),
    ]);
    const { container } = await renderSecretsPage(store);
    const shown = () => [...container.querySelectorAll("[data-secret-row]")].map((row) => row.getAttribute("data-secret-row"));
    for (const [category, ids] of [
      ["login", ["s2"]], ["card", ["s4"]], ["apiKey", ["s5"]], ["totp", ["s2", "s3"]], ["other", ["s1", "s6"]],
      ["all", ["s1", "s2", "s3", "s4", "s5", "s6"]],
    ] as const) {
      const button = container.querySelector<HTMLButtonElement>(`[data-vault-category="${category}"]`)!;
      await act(async () => { button.click(); });
      expect([button.getAttribute("aria-pressed"), button.lastElementChild?.textContent]).toEqual(["true", String(ids.length)]);
      expect(shown(), category).toEqual(ids);
      const rotate = [...container.querySelectorAll<HTMLElement>("[data-secret-row]")].filter((row) => findButton(row, "Rotate"));
      expect(rotate.map((row) => row.dataset.secretRow), category).toEqual(ids.filter((id) => ["s1", "s5", "s6"].includes(id)));
    }
    const search = container.querySelector<HTMLInputElement>('input[type="search"]')!;
    for (const [query, ids] of [["hooks.example.org", ["s1"]], ["eu.example.net", ["s5"]], ["webhook", ["s6"]], ["no-such-domain", []]] as const) {
      await act(async () => { setNativeValue(search, query); });
      expect(shown(), query).toEqual(ids);
    }
    await clickButton(container, "Clear filters");
    expect(shown()).toHaveLength(6);
  });

  it("sends only what the edit form changed, and never offers it for another machine", async () => {
    const plain = makeSecret({ id: "s1", name: "deploy" });
    const key = makeSecret({ id: "s2", name: "maps", itemKind: "api_key", agentAccess: "rule-from-a-newer-host", allowedHosts: ["eu.example.net"] });
    const newer = makeSecret({ id: "s3", name: "token", itemKind: "kind-from-a-newer-host", allowedHosts: ["eu.example.net"] });
    const command = vi.fn(async (body: { type: string; id?: string }) =>
      ({ ok: true, value: body.type === "list_secrets" ? { secrets: [plain, key, newer].map((entry) => ({ ...entry, vault: entry })) } : { secret: body.id === "s1" ? plain : key } }));
    const store = createHostSecretsStore(makeHostClient({ command }));
    const { container } = await renderSecretsPage(store);
    const edit = async (id: string, fields: Readonly<Record<string, string>>) => {
      await act(async () => { findButton(container.querySelector<HTMLElement>(`[data-secret-row="${id}"]`)!, "Edit")?.click(); });
      for (const [name, value] of Object.entries(fields)) {
        await act(async () => { setNativeValue(container.querySelector<HTMLInputElement>(`[name="${name}"]`)!, value); });
      }
      await clickButton(container, "Save changes");
      await flush();
    };
    await edit("s1", { editKind: "api_key", editRule: "ask_every_time", editHosts: "https://example.com/path" });
    expect(container.querySelector('[role="dialog"] [role="alert"]')?.textContent).toContain("Enter plain host names");
    expect(command).toHaveBeenCalledTimes(1);
    await edit("s1", { editHosts: "EU.example.net\nus.example.net." });
    const patch = { itemKind: "api_key", agentAccess: "ask_every_time", allowedHosts: ["eu.example.net", "us.example.net"] };
    expect(command).toHaveBeenLastCalledWith({ type: "update_secret_metadata", id: "s1", patch });
    expect(container.querySelector('[role="dialog"]')).toBeNull();
    // The host refuses the change to a plain value while the key has other sites, so they are cleared with it.
    await edit("s2", { editKind: "secret" });
    expect(command).toHaveBeenLastCalledWith({ type: "update_secret_metadata", id: "s2", patch: { itemKind: "secret", allowedHosts: [] } });
    await edit("s1", {});
    await edit("s3", {});
    expect(command).toHaveBeenCalledTimes(3);

    const { container: remote } = await renderSecretsPage(store, true);
    expect([remote.querySelectorAll("[data-secret-row]").length, findButton(remote, "Edit"), remote.textContent?.includes("GOAT encrypts each value")]).toEqual([3, undefined, false]);
  });

  it("keeps a refused edit open and never leaves the focus behind", async () => {
    const key = makeSecret({ id: "s1", name: "maps", itemKind: "api_key" });
    const updateSecret = vi.fn<SecretsStorePort["updateSecret"]>()
      .mockResolvedValueOnce({ ok: false, message: "Refused by the host" })
      .mockResolvedValue({ ok: true, entry: { ...key, itemKind: "secret" } });
    const { container } = await renderSecretsPage(makeMemoryStore([key], { updateSecret }).store);
    await act(async () => { container.querySelector<HTMLButtonElement>('[data-vault-category="apiKey"]')!.click(); });
    const open = () => act(async () => { const button = findButton(container, "Edit")!; button.focus(); button.click(); });
    const dialog = () => container.querySelector('[role="dialog"]');
    await open();
    expect(document.activeElement?.getAttribute("name")).toBe("editName");
    await act(async () => { document.activeElement!.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true })); });
    expect([dialog(), document.activeElement]).toEqual([null, findButton(container, "Edit")]);
    await open();
    await act(async () => { setNativeValue(container.querySelector<HTMLSelectElement>('[name="editKind"]')!, "secret"); });
    await clickButton(container, "Save changes");
    expect(dialog()?.querySelector('[role="alert"]')?.textContent).toContain("Refused by the host");
    await clickButton(container, "Save changes");
    await flush();
    // The entry left the chosen group, and its Edit button with it.
    expect([dialog(), findButton(container, "Edit"), document.activeElement?.id]).toEqual([null, undefined, "vault-credentials"]);
  });

  it("validates secret creation, blocks copy/cut, clears raw values, and preserves input on server error", async () => {
    let failFirst = true;
    const rawSecretValue = "sk-top-secret-never-render-9911";
    const { store, createSpy } = makeMemoryStore([], {
      createSecret: vi.fn(async (input: CreateSecretInput): Promise<SecretsMutationResult<SecretEntry>> => {
        if (failFirst) {
          failFirst = false;
          return { ok: false, message: "Name already exists in vault." };
        }
        return { ok: true, entry: makeSecret({ id: "s-new", name: input.name, scope: input.scope, domain: input.domain ?? null }) };
      }),
    });
    const { container } = await renderSecretsPage(store);
    await clickButton(container, "Add secret");

    const nameInput = container.querySelector<HTMLInputElement>('input[name="secretName"]');
    const scopeSelect = container.querySelector<HTMLSelectElement>('select[name="secretScope"]');
    const domainInput = container.querySelector<HTMLInputElement>('input[name="secretDomain"]');
    const valueInput = container.querySelector<HTMLInputElement>('input[name="secretValue"]');
    expect(nameInput && scopeSelect && domainInput && valueInput).toBeTruthy();

    // Copy and cut are blocked on secret value inputs.
    expect(isEventPrevented(valueInput, "copy")).toBe(true);
    expect(isEventPrevented(valueInput, "cut")).toBe(true);

    // Invalid name with path separator is rejected client-side; raw secret stays out of HTML attributes & innerHTML.
    await act(async () => {
      setNativeValue(nameInput!, "bad/secret");
      setNativeValue(valueInput!, rawSecretValue);
    });
    expect(valueInput!.getAttribute("value")).toBeNull();
    expect(container.innerHTML).not.toContain(rawSecretValue);
    await clickButton(container, "Save secret");
    expect(container.textContent).toContain("Secret names cannot contain / or \\.");
    expect(createSpy).not.toHaveBeenCalled();

    // Fix name; first submit fails on server and preserves user input without leaking secret into innerHTML.
    await act(async () => {
      setNativeValue(nameInput!, "billing-api-key");
      setNativeValue(scopeSelect!, "provider");
      setNativeValue(domainInput!, "billing.example.com");
    });
    await clickButton(container, "Save secret");
    await flush();

    expect(container.textContent).toContain("Name already exists in vault.");
    expect(nameInput!.value).toBe("billing-api-key");
    expect(domainInput!.value).toBe("billing.example.com");
    expect(valueInput!.value).toBe(rawSecretValue);
    expect(valueInput!.getAttribute("value")).toBeNull();
    expect(container.innerHTML).not.toContain(rawSecretValue);

    // Second submit succeeds; raw secret must never appear anywhere in DOM HTML/text.
    await clickButton(container, "Save secret");
    await flush();
    expect(container.textContent).toContain("billing-api-key");
    expect(container.textContent).toContain(MASKED_SECRET_DISPLAY);
    expect(container.innerHTML).not.toContain(rawSecretValue);
    expect(container.textContent).not.toContain(rawSecretValue);

    // Masked display element blocks copy events too.
    const maskEl = container.querySelector<HTMLElement>('[data-secret-mask="s-new"]');
    expect(maskEl).not.toBeNull();
    expect(isEventPrevented(maskEl, "copy")).toBe(true);
  });

  it("rotates a masked secret without leaking the new value and requires inline confirmation for revoke", async () => {
    const confirmSpy = vi.spyOn(window, "confirm");
    const replacementSecret = "rotated-secret-value-8822";
    const { store, rotateSpy, revokeSpy } = makeMemoryStore([
      makeSecret({ id: "s1", name: "deploy-token", scope: "project", domain: "ci.example.com" }),
    ]);
    const { container } = await renderSecretsPage(store);

    await clickButton(container, "Rotate");
    const rotateInput = container.querySelector<HTMLInputElement>('[data-secret-rotate-input="s1"]');
    expect(rotateInput).not.toBeNull();
    expect(rotateInput!.value).toBe("");

    await act(async () => { setNativeValue(rotateInput!, replacementSecret); });
    expect(rotateInput!.getAttribute("value")).toBeNull();
    expect(container.innerHTML).not.toContain(replacementSecret);
    await clickButton(container, "Save new value");
    await flush();

    expect(rotateSpy).toHaveBeenCalledWith({ id: "s1", value: replacementSecret });
    expect(container.innerHTML).not.toContain(replacementSecret);
    expect(container.textContent).toContain('Rotated secret "deploy-token".');

    // Revoke requires inline confirmation; Cancel does not call revokeSecret.
    await clickButton(container, "Revoke");
    expect(container.textContent).toContain('Revoke "deploy-token"?');
    await clickButton(container, "Cancel");
    expect(revokeSpy).not.toHaveBeenCalled();

    // Confirming revoke removes the entry without ever using window.confirm.
    await clickButton(container, "Revoke");
    await clickButton(container, "Confirm revoke");
    await flush();
    expect(confirmSpy).not.toHaveBeenCalled();
    expect(revokeSpy).toHaveBeenCalledWith("s1");
    expect(container.querySelectorAll("[data-secret-row]")).toHaveLength(0);
  });

  it("renders live EN and KO translations reactively via document.documentElement.lang", async () => {
    const { store } = makeMemoryStore([makeSecret({ id: "s1", name: "ops-token", domain: "ops.example.com" })]);
    const { container } = await renderSecretsPage(store);
    expect(container.textContent).toContain("Write-only protection");
    expect(container.textContent).toContain("Add secret");

    await act(async () => { document.documentElement.lang = "ko"; });
    await vi.waitFor(() => {
      for (const ko of ["시크릿", "쓰기 전용 보호", "시크릿 추가", "값 교체", "폐기"]) {
        expect(container.textContent).toContain(ko);
      }
    });
  });

  it("maps real host bad_frame errors to the honest unavailable state", async () => {
    const store = createHostSecretsStore(
      makeHostClient({
        command: vi.fn(async () => ({
          type: "command_result" as const, reqId: "r-bad-frame", ok: false as const,
          error: { code: "bad_frame", reason: "bad_frame", message: "not a valid list_secrets frame" },
        })),
      }),
    );
    expect(await store.listSecrets()).toMatchObject({ ok: false, kind: "unavailable" });

    const { container } = await renderSecretsPage(store);
    expect(container.textContent).toContain("Secrets management unavailable on this host");
    expect(container.textContent).not.toContain("Could not load secrets");
  });

  it("gates WS secret commands on host_status capability so unsupported hosts never receive unknown frames", async () => {
    const command = vi.fn();
    const unsupportedStore = createHostSecretsStore(
      makeHostClient({ command, hostStatus: { type: "host_status", subId: "s-1", forge: true } }),
    );
    expect(await unsupportedStore.listSecrets()).toEqual({ ok: false, kind: "unavailable" });
    expect(await unsupportedStore.createSecret({ name: "api-key", scope: "global", value: "secret-val" })).toMatchObject({
      ok: false, code: "unavailable",
    });
    expect(command).not.toHaveBeenCalled();

    const supportedCommand = vi.fn(async (body: { type: string }) =>
      body.type === "list_secrets"
        ? {
            type: "command_result" as const, reqId: "r-1", ok: true as const,
            value: { secrets: [{ id: "sec-1", name: "deploy-key", scope: "global", domain: "api.example.com", source: "local_vault", createdAt: "2026-12-01T00:00:00.000Z" }] },
          }
        : { type: "command_result" as const, reqId: "r-2", ok: true as const, value: {} },
    );
    const supportedStore = createHostSecretsStore(
      makeHostClient({ command: supportedCommand, hostStatus: { type: "host_status", subId: "s-2", secrets: true } }),
    );
    const okListed = await supportedStore.listSecrets();
    expect(okListed.ok).toBe(true);
    if (okListed.ok) expect(okListed.secrets.map((s) => s.name)).toEqual(["deploy-key"]);
    expect(supportedCommand).toHaveBeenCalledWith({ type: "list_secrets" });
  });
});

describe("SecretsSettingsPage honest vault status (agents use stored secrets only through GOAT)", () => {
  it("says that agents use secrets only through GOAT, that GOAT encrypts values, and when it asks", async () => {
    const { container } = await renderSecretsPage(
      makeMemoryStore([makeSecret({ id: "s1", name: "deploy-token", domain: "ci.example.com" })]).store,
    );
    const status = container.querySelector<HTMLElement>('[data-secrets-agent-access="through-goat"]');
    expect(status?.textContent).toContain("Agents ask GOAT to use a secret");
    expect(status?.textContent).toContain("GOAT doesn't show the value to the agent. In full access GOAT asks you only when the secret's rule says so, or when no person started the run");

    const text = container.textContent ?? "";
    expect(text).toContain("GOAT encrypts each value before it saves it on this host. GOAT doesn't show or copy a value again after you save it.");
    expect(text).not.toContain("runtime access");

    await clickButton(container, "Revoke");
    expect(container.textContent).toContain('Revoke "deploy-token"? Its value is deleted from this host and cannot be recovered.');
    expect(container.textContent).not.toContain("stop authenticating");
  });

  it("keeps the agent access status visible in the empty and disconnected states", async () => {
    const { container } = await renderSecretsPage(makeMemoryStore([]).store);
    expect(container.textContent).toContain("No secrets stored yet");
    expect(container.textContent).not.toContain("Agents cannot use them yet.");
    expect(container.textContent).not.toContain("without placing raw tokens in prompts or config files");
    expect(container.querySelector('[data-secrets-agent-access="through-goat"]')).not.toBeNull();

    const { container: noHost } = await renderSecretsPage();
    expect(noHost.querySelector('[role="alert"]')?.textContent).toContain("Host not connected");
    expect(noHost.querySelector('[data-secrets-agent-access="through-goat"]')).not.toBeNull();
  });

  it("renders the agent access status in Korean", async () => {
    const { container } = await renderSecretsPage(makeMemoryStore([makeSecret({ id: "s1", name: "ops-token" })]).store);
    await act(async () => { document.documentElement.lang = "ko"; });
    await vi.waitFor(() => {
      const status = container.querySelector<HTMLElement>('[data-secrets-agent-access="through-goat"]');
      expect(status?.textContent).toContain("에이전트는 GOAT에 시크릿 사용을 요청해요");
    });
    expect(container.textContent).not.toContain("에이전트에는 허용된 범위 내에서만 전달돼요");
  });

  it("keeps every locale's Secrets and search catalogs key-synchronized with English", () => {
    const dir = path.resolve(__dirname, "../i18n/translations");
    const locales = fs.readdirSync(dir, { withFileTypes: true }).filter((d) => d.isDirectory()).map((d) => d.name).sort();
    expect(locales).toEqual(["de", "en", "es", "fr", "ja", "ko", "pt-BR", "ru", "zh"]);
    const read = (locale: string, file: string): Record<string, string> =>
      JSON.parse(fs.readFileSync(path.join(dir, locale, file), "utf8")) as Record<string, string>;
    const enSecrets = read("en", "settings.secrets.json");
    expect(enSecrets["settings.secrets.agentAccessTitle"]).toBe("Agents ask GOAT to use a secret");
    const deniedClaims: Readonly<Record<string, readonly string[]>> = {
      en: ["runtime access", "stop authenticating", "without placing raw tokens"],
      de: ["Laufzeitzugriff", "nicht mehr authentifiziert", "ohne Roh-Tokens", "Schreibgeschützt"],
      es: ["acceso en tiempo de ejecución", "dejará de autenticarse", "sin poner tokens"],
      fr: ["accès d’exécution", "cessera immédiatement", "sans placer de jetons"],
      ja: ["実行時アクセス", "認証できなくなります", "生のトークン"],
      ko: ["허용된 범위 내에서만 전달", "인증이 중단", "안전하게 보관", "토큰을 직접 적지 않고도"],
      "pt-BR": ["acesso de execução", "deixará de se autenticar", "sem colocar tokens"],
      ru: ["доступ во время работы", "перестанут проходить аутентификацию", "не вставляя токены"],
      zh: ["运行时访问", "无法认证", "无需把原始令牌"],
    };
    for (const locale of locales) {
      const secrets = read(locale, "settings.secrets.json");
      expect(Object.keys(secrets).sort(), locale).toEqual(Object.keys(enSecrets).sort());
      for (const key of ["settings.secrets.agentAccessTitle", "settings.secrets.agentAccessBody"]) {
        expect(secrets[key]?.trim(), `${locale} ${key}`).toBeTruthy();
      }
      const searchBlurb = read(locale, "settings.search.json")["settings.search.pageSecrets.description"] ?? "";
      expect(searchBlurb.trim(), locale).toBeTruthy();
      const shown = [...Object.values(secrets), searchBlurb].join("\n");
      for (const claim of deniedClaims[locale] ?? []) expect(shown, `${locale}: ${claim}`).not.toContain(claim);
      expect(deniedClaims[locale], locale).toBeDefined();
    }
  });
});
