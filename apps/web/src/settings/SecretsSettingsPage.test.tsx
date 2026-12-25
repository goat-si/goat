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

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
  document.body.innerHTML = "";
  document.documentElement.lang = "en";
  setWebLocaleForTest(null);
  vi.restoreAllMocks();
});

function setNativeValue(element: HTMLInputElement | HTMLSelectElement, value: string): void {
  const proto =
    element instanceof HTMLSelectElement
      ? HTMLSelectElement.prototype
      : HTMLInputElement.prototype;
  const descriptor = Object.getOwnPropertyDescriptor(proto, "value");
  descriptor?.set?.call(element, value);
  element.dispatchEvent(new Event("input", { bubbles: true }));
  element.dispatchEvent(new Event("change", { bubbles: true }));
}

async function flush(): Promise<void> {
  await act(async () => {
    await Promise.resolve();
    await new Promise((resolve) => setTimeout(resolve, 10));
  });
}

function makeSecret(
  overrides: Partial<SecretEntry> & { readonly id: string; readonly name: string },
): SecretEntry {
  return {
    scope: "global",
    domain: "api.example.com",
    projectTitle: null,
    description: null,
    source: "local_vault",
    providerHint: null,
    createdAt: "2026-12-01T08:00:00.000Z",
    rotatedAt: null,
    lastUsedAt: null,
    ...overrides,
  };
}

function makeMemoryStore(
  initial: readonly SecretEntry[],
  overrides?: Partial<SecretsStorePort>,
): {
  readonly store: SecretsStorePort;
  readonly listSpy: ReturnType<typeof vi.fn>;
  readonly createSpy: ReturnType<typeof vi.fn>;
  readonly rotateSpy: ReturnType<typeof vi.fn>;
  readonly revokeSpy: ReturnType<typeof vi.fn>;
} {
  let entries = [...initial];
  const listSpy = vi.fn(async (): Promise<SecretsListResult> => ({
    ok: true,
    secrets: [...entries],
  }));
  const createSpy = vi.fn(
    async (input: CreateSecretInput): Promise<SecretsMutationResult<SecretEntry>> => {
      const created: SecretEntry = {
        id: `sec-${entries.length + 1}`,
        name: input.name,
        scope: input.scope,
        domain: input.domain ?? null,
        projectTitle: null,
        description: input.description ?? null,
        source: "local_vault",
        providerHint: null,
        createdAt: "2026-12-01T12:00:00.000Z",
        rotatedAt: null,
        lastUsedAt: null,
      };
      entries = [created, ...entries];
      return { ok: true, entry: created };
    },
  );
  const rotateSpy = vi.fn(
    async (input: RotateSecretInput): Promise<SecretsMutationResult<SecretEntry>> => {
      const existing = entries.find((item) => item.id === input.id);
      if (!existing) return { ok: false, message: "Not found" };
      const updated: SecretEntry = { ...existing, rotatedAt: "2026-12-01T15:30:00.000Z" };
      entries = entries.map((item) => (item.id === input.id ? updated : item));
      return { ok: true, entry: updated };
    },
  );
  const revokeSpy = vi.fn(async (id: string): Promise<SecretsMutationResult> => {
    entries = entries.filter((item) => item.id !== id);
    return { ok: true };
  });

  const store: SecretsStorePort = {
    listSecrets: overrides?.listSecrets ?? listSpy,
    createSecret: overrides?.createSecret ?? createSpy,
    rotateSecret: overrides?.rotateSecret ?? rotateSpy,
    revokeSecret: overrides?.revokeSecret ?? revokeSpy,
  };
  return { store, listSpy, createSpy, rotateSpy, revokeSpy };
}

async function renderSecretsPage(
  store?: SecretsStorePort,
): Promise<{ readonly container: HTMLDivElement; readonly root: Root }> {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(store ? <SecretsSettingsMain store={store} /> : <SecretsSettingsMain />);
  });
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  return { container, root };
}

function findButton(container: HTMLElement, label: string): HTMLButtonElement | undefined {
  return [...container.querySelectorAll<HTMLButtonElement>("button")].find(
    (btn) => btn.textContent?.trim() === label,
  );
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
      listSecrets: () =>
        new Promise((resolve) => {
          resolveList = resolve;
        }),
      createSecret: vi.fn(),
      rotateSecret: vi.fn(),
      revokeSecret: vi.fn(),
    };

    const { container } = await renderSecretsPage(store);
    expect(container.querySelector('[role="status"]')?.textContent).toContain("Loading secrets");

    await act(async () => {
      resolveList?.({ ok: true, secrets: [] });
    });
    await flush();

    expect(container.textContent).toContain("No secrets stored yet");
    const addButtons = [...container.querySelectorAll<HTMLButtonElement>("button")].filter(
      (btn) => btn.textContent?.trim() === "Add secret",
    );
    expect(addButtons.length).toBeGreaterThanOrEqual(2);
    await act(async () => {
      addButtons[addButtons.length - 1]?.click();
    });
    expect(container.querySelector('input[name="secretName"]')).not.toBeNull();
  });

  it("surfaces error state with working retry action and honest disconnected state without host", async () => {
    const { container: noHostContainer } = await renderSecretsPage();
    await flush();
    expect(noHostContainer.querySelector('[role="alert"]')?.textContent).toContain(
      "Host not connected",
    );

    let attempt = 0;
    const listSecrets = vi.fn(async (): Promise<SecretsListResult> => {
      attempt += 1;
      if (attempt === 1) {
        return { ok: false, kind: "error", message: "Vault locked on host." };
      }
      return {
        ok: true,
        secrets: [makeSecret({ id: "s1", name: "release-key", domain: "releases.example.com" })],
      };
    });
    const { store } = makeMemoryStore([], { listSecrets });
    const { container } = await renderSecretsPage(store);
    await flush();

    expect(container.querySelector('[role="alert"]')?.textContent).toContain("Vault locked on host.");
    const retryBtn = findButton(container, "Try again");
    expect(retryBtn).toBeDefined();

    await act(async () => {
      retryBtn?.click();
    });
    await flush();

    expect(listSecrets).toHaveBeenCalledTimes(2);
    expect(container.textContent).toContain("release-key");
  });

  it("filters secrets by scope tab and domain/name search query", async () => {
    const { store } = makeMemoryStore([
      makeSecret({ id: "s1", name: "global-key", scope: "global", domain: "api.example.com" }),
      makeSecret({ id: "s2", name: "mcp-auth", scope: "mcp", domain: "tools.example.net" }),
      makeSecret({ id: "s3", name: "hook-signing", scope: "webhook", domain: "hooks.example.org" }),
    ]);
    const { container } = await renderSecretsPage(store);
    await flush();

    expect(container.querySelectorAll("[data-secret-row]")).toHaveLength(3);

    const mcpTab = [...container.querySelectorAll<HTMLButtonElement>('[role="tab"]')].find((tab) =>
      tab.textContent?.includes("MCP"),
    );
    expect(mcpTab).toBeDefined();
    await act(async () => {
      mcpTab?.click();
    });
    expect(container.querySelectorAll("[data-secret-row]")).toHaveLength(1);
    expect(container.textContent).toContain("mcp-auth");

    const allTab = [...container.querySelectorAll<HTMLButtonElement>('[role="tab"]')].find((tab) =>
      tab.textContent?.includes("All"),
    );
    await act(async () => {
      allTab?.click();
    });

    const searchInput = container.querySelector<HTMLInputElement>('input[type="search"]');
    expect(searchInput).not.toBeNull();
    await act(async () => {
      if (searchInput) setNativeValue(searchInput, "hooks.example.org");
    });
    expect(container.querySelectorAll("[data-secret-row]")).toHaveLength(1);
    expect(container.textContent).toContain("hook-signing");

    await act(async () => {
      if (searchInput) setNativeValue(searchInput, "no-such-domain");
    });
    expect(container.textContent).toContain("No matching secrets");
    await act(async () => {
      findButton(container, "Clear filters")?.click();
    });
    expect(container.querySelectorAll("[data-secret-row]")).toHaveLength(3);
  });

  it("validates secret creation, blocks copy/cut, clears raw values, and preserves input on server error", async () => {
    let failFirst = true;
    const rawSecretValue = "sk-top-secret-never-render-9911";
    const { store, createSpy } = makeMemoryStore([], {
      createSecret: vi.fn(
        async (input: CreateSecretInput): Promise<SecretsMutationResult<SecretEntry>> => {
        if (failFirst) {
          failFirst = false;
          return { ok: false, message: "Name already exists in vault." };
        }
        return {
          ok: true,
          entry: makeSecret({
            id: "s-new",
            name: input.name,
            scope: input.scope,
            domain: input.domain ?? null,
          }),
        };
      }),
    });
    const { container } = await renderSecretsPage(store);
    await flush();

    await act(async () => {
      findButton(container, "Add secret")?.click();
    });

    const nameInput = container.querySelector<HTMLInputElement>('input[name="secretName"]');
    const scopeSelect = container.querySelector<HTMLSelectElement>('select[name="secretScope"]');
    const domainInput = container.querySelector<HTMLInputElement>('input[name="secretDomain"]');
    const valueInput = container.querySelector<HTMLInputElement>('input[name="secretValue"]');
    expect(nameInput && scopeSelect && domainInput && valueInput).toBeTruthy();

    // Copy and cut are blocked on secret value inputs.
    const copyEvent = new Event("copy", { bubbles: true, cancelable: true });
    valueInput?.dispatchEvent(copyEvent);
    expect(copyEvent.defaultPrevented).toBe(true);

    const cutEvent = new Event("cut", { bubbles: true, cancelable: true });
    valueInput?.dispatchEvent(cutEvent);
    expect(cutEvent.defaultPrevented).toBe(true);

    // Invalid name with path separator is rejected client-side; raw secret stays out of HTML attributes & innerHTML while typing.
    await act(async () => {
      if (nameInput) setNativeValue(nameInput, "bad/secret");
      if (valueInput) setNativeValue(valueInput, rawSecretValue);
    });
    expect(valueInput?.getAttribute("value")).toBeNull();
    expect(container.innerHTML).not.toContain(rawSecretValue);
    await act(async () => {
      findButton(container, "Save secret")?.click();
    });
    expect(container.textContent).toContain("Secret names cannot contain / or \\.");
    expect(createSpy).not.toHaveBeenCalled();

    // Fix name; first submit fails on server and preserves user input without leaking secret into innerHTML!
    await act(async () => {
      if (nameInput) setNativeValue(nameInput, "billing-api-key");
      if (scopeSelect) setNativeValue(scopeSelect, "provider");
      if (domainInput) setNativeValue(domainInput, "billing.example.com");
    });
    await act(async () => {
      findButton(container, "Save secret")?.click();
    });
    await flush();

    expect(container.textContent).toContain("Name already exists in vault.");
    expect(nameInput?.value).toBe("billing-api-key");
    expect(domainInput?.value).toBe("billing.example.com");
    expect(valueInput?.value).toBe(rawSecretValue);
    expect(valueInput?.getAttribute("value")).toBeNull();
    expect(container.innerHTML).not.toContain(rawSecretValue);

    // Second submit succeeds; raw secret must never appear anywhere in DOM HTML/text!
    await act(async () => {
      findButton(container, "Save secret")?.click();
    });
    await flush();

    expect(container.textContent).toContain("billing-api-key");
    expect(container.textContent).toContain(MASKED_SECRET_DISPLAY);
    expect(container.innerHTML).not.toContain(rawSecretValue);
    expect(container.textContent).not.toContain(rawSecretValue);

    // Masked display element blocks copy events too.
    const maskEl = container.querySelector<HTMLElement>('[data-secret-mask="s-new"]');
    expect(maskEl).not.toBeNull();
    const maskCopy = new Event("copy", { bubbles: true, cancelable: true });
    maskEl?.dispatchEvent(maskCopy);
    expect(maskCopy.defaultPrevented).toBe(true);
  });

  it("rotates a masked secret without leaking the new value and requires inline confirmation for revoke", async () => {
    const confirmSpy = vi.spyOn(window, "confirm");
    const replacementSecret = "rotated-secret-value-8822";
    const { store, rotateSpy, revokeSpy } = makeMemoryStore([
      makeSecret({ id: "s1", name: "deploy-token", scope: "project", domain: "ci.example.com" }),
    ]);

    const { container } = await renderSecretsPage(store);
    await flush();

    // Open Rotate panel; input must start empty.
    await act(async () => {
      findButton(container, "Rotate")?.click();
    });
    const rotateInput = container.querySelector<HTMLInputElement>('[data-secret-rotate-input="s1"]');
    expect(rotateInput).not.toBeNull();
    expect(rotateInput?.value).toBe("");

    await act(async () => {
      if (rotateInput) setNativeValue(rotateInput, replacementSecret);
    });
    expect(rotateInput?.getAttribute("value")).toBeNull();
    expect(container.innerHTML).not.toContain(replacementSecret);
    await act(async () => {
      findButton(container, "Save new value")?.click();
    });
    await flush();

    expect(rotateSpy).toHaveBeenCalledWith({ id: "s1", value: replacementSecret });
    expect(container.innerHTML).not.toContain(replacementSecret);
    expect(container.textContent).toContain('Rotated secret "deploy-token".');

    // Revoke requires inline confirmation; Cancel does not call revokeSecret.
    await act(async () => {
      findButton(container, "Revoke")?.click();
    });
    expect(container.textContent).toContain('Revoke "deploy-token"?');
    await act(async () => {
      findButton(container, "Cancel")?.click();
    });
    expect(revokeSpy).not.toHaveBeenCalled();

    // Confirming revoke removes the entry without ever using window.confirm.
    await act(async () => {
      findButton(container, "Revoke")?.click();
    });
    await act(async () => {
      findButton(container, "Confirm revoke")?.click();
    });
    await flush();

    expect(confirmSpy).not.toHaveBeenCalled();
    expect(revokeSpy).toHaveBeenCalledWith("s1");
    expect(container.querySelectorAll("[data-secret-row]")).toHaveLength(0);
  });

  it("renders live EN and KO translations reactively via document.documentElement.lang", async () => {
    const { store } = makeMemoryStore([
      makeSecret({ id: "s1", name: "ops-token", scope: "global", domain: "ops.example.com" }),
    ]);
    const { container } = await renderSecretsPage(store);
    await flush();

    expect(container.textContent).toContain("Write-only protection");
    expect(container.textContent).toContain("Add secret");

    await act(async () => {
      document.documentElement.lang = "ko";
      await new Promise((resolve) => setTimeout(resolve, 15));
    });

    expect(container.textContent).toContain("시크릿");
    expect(container.textContent).toContain("쓰기 전용 보호");
    expect(container.textContent).toContain("시크릿 추가");
    expect(container.textContent).toContain("값 교체");
    expect(container.textContent).toContain("폐기");
  });

  it("maps real host bad_frame errors to the honest unavailable state", async () => {
    const fakeClient = {
      getSnapshot: () => ({ connection: "open" as const }),
      command: vi.fn(async () => ({
        type: "command_result" as const,
        reqId: "r-bad-frame",
        ok: false as const,
        error: {
          code: "bad_frame",
          reason: "bad_frame",
          message: "not a valid list_secrets frame",
        },
      })),
    };
    const store = createHostSecretsStore(fakeClient as never);
    const listed = await store.listSecrets();
    expect(listed.ok).toBe(false);
    if (!listed.ok) {
      expect(listed.kind).toBe("unavailable");
    }

    const { container } = await renderSecretsPage(store);
    await flush();
    expect(container.textContent).toContain("Secrets management unavailable on this host");
    expect(container.textContent).not.toContain("Could not load secrets");
  });

  it("gates WS secret commands on host_status capability so unsupported hosts never receive unknown frames", async () => {
    const command = vi.fn();
    const unsupportedClient = {
      getSnapshot: () => ({ connection: "open" as const }),
      watchHostStatus: (cb: (status: Record<string, unknown> | null) => void) => {
        cb({ type: "host_status", subId: "s-1", forge: true });
        return () => {};
      },
      command,
    };

    const unsupportedStore = createHostSecretsStore(unsupportedClient as never);
    const listed = await unsupportedStore.listSecrets();
    expect(listed).toEqual({ ok: false, kind: "unavailable" });
    const created = await unsupportedStore.createSecret({
      name: "api-key",
      scope: "global",
      value: "secret-val",
    });
    expect(created.ok).toBe(false);
    if (!created.ok) expect(created.code).toBe("unavailable");
    expect(command).not.toHaveBeenCalled();

    const supportedCommand = vi.fn(async (body: { type: string }) => {
      if (body.type === "list_secrets") {
        return {
          type: "command_result" as const,
          reqId: "r-1",
          ok: true as const,
          value: {
            secrets: [
              {
                id: "sec-1",
                name: "deploy-key",
                scope: "global",
                domain: "api.example.com",
                source: "local_vault",
                createdAt: "2026-12-01T00:00:00.000Z",
              },
            ],
          },
        };
      }
      return { type: "command_result" as const, reqId: "r-2", ok: true as const, value: {} };
    });
    const supportedClient = {
      getSnapshot: () => ({ connection: "open" as const }),
      watchHostStatus: (cb: (status: Record<string, unknown> | null) => void) => {
        cb({ type: "host_status", subId: "s-2", secrets: true });
        return () => {};
      },
      command: supportedCommand,
    };

    const supportedStore = createHostSecretsStore(supportedClient as never);
    const okListed = await supportedStore.listSecrets();
    expect(okListed.ok).toBe(true);
    if (okListed.ok) {
      expect(okListed.secrets.map((s) => s.name)).toEqual(["deploy-key"]);
    }
    expect(supportedCommand).toHaveBeenCalledWith({ type: "list_secrets" });
  });
});

describe("SecretsSettingsPage honest vault status (agents use stored secrets only through GOAT)", () => {
  it("says that agents use secrets only through GOAT, with no encryption or runtime-access claim", async () => {
    const { store } = makeMemoryStore([
      makeSecret({ id: "s1", name: "deploy-token", scope: "global", domain: "ci.example.com" }),
    ]);
    const { container } = await renderSecretsPage(store);
    await flush();

    const status = container.querySelector<HTMLElement>('[data-secrets-agent-access="through-goat"]');
    expect(status).not.toBeNull();
    expect(status?.textContent).toContain("Agents ask GOAT to use a secret");
    expect(status?.textContent).toContain("GOAT asks you first and doesn't show the value to the agent.");

    const text = container.textContent ?? "";
    expect(text).toContain("They are not encrypted, and GOAT never shows or copies a value again after you save it.");
    expect(text).not.toContain("encrypted on the host");
    expect(text).not.toContain("runtime access");

    await act(async () => {
      findButton(container, "Revoke")?.click();
    });
    expect(container.textContent).toContain('Revoke "deploy-token"? Its value is deleted from this host and cannot be recovered.');
    expect(container.textContent).not.toContain("stop authenticating");
  });

  it("keeps the agent access status visible in the empty and disconnected states", async () => {
    const { store } = makeMemoryStore([]);
    const { container } = await renderSecretsPage(store);
    await flush();
    expect(container.textContent).toContain("No secrets stored yet");
    expect(container.textContent).not.toContain("Agents cannot use them yet.");
    expect(container.textContent).not.toContain("without placing raw tokens in prompts or config files");
    expect(container.querySelector('[data-secrets-agent-access="through-goat"]')).not.toBeNull();

    const { container: noHost } = await renderSecretsPage();
    await flush();
    expect(noHost.querySelector('[role="alert"]')?.textContent).toContain("Host not connected");
    expect(noHost.querySelector('[data-secrets-agent-access="through-goat"]')).not.toBeNull();
  });

  it("renders the agent access status in Korean without the old encryption claim", async () => {
    const { store } = makeMemoryStore([makeSecret({ id: "s1", name: "ops-token" })]);
    const { container } = await renderSecretsPage(store);
    await flush();
    document.documentElement.lang = "ko";
    await flush();
    const status = container.querySelector<HTMLElement>('[data-secrets-agent-access="through-goat"]');
    expect(status?.textContent).toContain("에이전트는 GOAT에 시크릿 사용을 요청해요");
    expect(container.textContent).not.toContain("암호화해 저장");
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
    // The claims the vault cannot back today (encrypted at rest, agents get runtime access, revoking stops a live
    // integration, a replacement for tokens in config files, "safely"), as each locale phrased them before.
    const deniedClaims: Readonly<Record<string, readonly string[]>> = {
      en: ["encrypted on the host", "runtime access", "stop authenticating", "without placing raw tokens"],
      // "Schreibgeschützt" means read-only: write-only here is "nur beschreibbar".
      de: ["auf dem Host verschlüsselt", "Laufzeitzugriff", "nicht mehr authentifiziert", "ohne Roh-Tokens", "Schreibgeschützt"],
      es: ["se cifran en el host", "acceso en tiempo de ejecución", "dejará de autenticarse", "sin poner tokens"],
      fr: ["chiffrées sur l’hôte", "accès d’exécution", "cessera immédiatement", "sans placer de jetons"],
      ja: ["ホスト上で暗号化され", "実行時アクセス", "認証できなくなります", "生のトークン"],
      ko: ["암호화해 저장", "허용된 범위 내에서만 전달", "인증이 중단", "안전하게 보관", "토큰을 직접 적지 않고도"],
      "pt-BR": ["criptografados no host", "acesso de execução", "deixará de se autenticar", "sem colocar tokens"],
      ru: ["шифруются на хосте", "доступ во время работы", "перестанут проходить аутентификацию", "не вставляя токены"],
      zh: ["在主机上加密", "运行时访问", "无法认证", "无需把原始令牌"],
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
