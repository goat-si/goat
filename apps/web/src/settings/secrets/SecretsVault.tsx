import { useId, useState } from "react";
import { useWebT, type WebLocale, type WebTranslationKey } from "../../i18n/index.ts";
import { INK, MUTED, text } from "../../providers/ui.tsx";
import { CARD_STYLE, INPUT_STYLE, PRIMARY_BUTTON, SECONDARY_BUTTON } from "../projects/styles.tsx";
import type { SecretsCopy } from "./copy.ts";
import { SecretRowCard, type SecretRowCardProps } from "./SecretRowCard.tsx";
import { useVaultActivity, VaultActivity } from "./VaultActivity.tsx";
import { filterSecrets, isInCategory, VAULT_CATEGORIES, type SecretEntry, type VaultCategory } from "./types.ts";

const CATEGORY_LABEL: Readonly<Record<VaultCategory, WebTranslationKey>> = {
  all: "settings.secrets.category.all",
  login: "settings.secrets.category.login",
  card: "settings.secrets.category.card",
  apiKey: "settings.secrets.category.apiKey",
  totp: "settings.secrets.category.totp",
  other: "settings.secrets.category.other",
};

/** The groups of the Vault on the left and the entries of the chosen one on the right. */
export function SecretsVault({ secrets, copy, locale, onAdd, ...changes }: {
  readonly secrets: readonly SecretEntry[];
  readonly copy: SecretsCopy;
  readonly locale: WebLocale;
  readonly onAdd: () => void;
} & Pick<SecretRowCardProps, "onRotate" | "onRevoke" | "onUpdate">) {
  const webT = useWebT();
  const searchId = useId();
  const [category, setCategory] = useState<VaultCategory>("all");
  const [query, setQuery] = useState("");
  const [showsActivity, setShowsActivity] = useState(false);
  const { activity, open, more } = useVaultActivity();
  const shown = filterSecrets(secrets, category, query, copy.scopes);

  return (
    <div className="goat2-vault-panes">
      <div role="group" aria-label={webT("settings.secrets.categoriesLabel")} className="goat2-vault-categories">
        {VAULT_CATEGORIES.map((item) => (
          <button key={item} type="button" className="goat2-vault-category" data-vault-category={item} aria-pressed={!showsActivity && category === item} onClick={() => {
            setCategory(item);
            setShowsActivity(false);
          }}>
            <span>{webT(CATEGORY_LABEL[item])}</span>
            <span>{secrets.filter((entry) => isInCategory(entry, item)).length}</span>
          </button>
        ))}
        {/* The history of another machine's Vault is not read from here, and neither is it changed. */}
        {changes.onUpdate ? (
          <button type="button" className="goat2-vault-category" data-vault-category="activity" aria-pressed={showsActivity} onClick={() => {
            setShowsActivity(true);
            open();
          }}>
            <span>{webT("settings.secrets.activity.title")}</span>
          </button>
        ) : null}
      </div>

      <section id="vault-credentials" tabIndex={-1} aria-label={webT(showsActivity ? "settings.secrets.activity.title" : CATEGORY_LABEL[category])} style={{ display: "flex", flexDirection: "column", gap: 10, minWidth: 0 }}>
        {showsActivity ? <VaultActivity activity={activity} secrets={secrets} copy={copy} locale={locale} onMore={more} /> : (
          <>
            <label htmlFor={searchId} style={{ position: "absolute", width: 1, height: 1, overflow: "hidden", clipPath: "inset(50%)" }}>
              {copy.searchLabel}
            </label>
            <input id={searchId} type="search" value={query} placeholder={copy.searchPlaceholder} onChange={(event) => setQuery(event.target.value)} style={{ ...INPUT_STYLE, width: "100%" }} />
            {shown.length > 0 ? (
              <div className="goat2-vault-rows" style={{ ...CARD_STYLE, gap: 0, padding: 0 }}>
                {shown.map((entry) => <SecretRowCard key={entry.id} entry={entry} locale={locale} copy={copy} {...changes} />)}
              </div>
            ) : (
              <div style={{ ...CARD_STYLE, alignItems: "flex-start" }}>
                <div style={text(14, INK, 600)}>{secrets.length === 0 ? copy.emptyTitle : copy.filteredEmptyTitle}</div>
                <p style={{ ...text(13, MUTED), margin: 0, maxWidth: "65ch" }}>{secrets.length === 0 ? copy.emptyBody : copy.filteredEmptyBody}</p>
                {secrets.length === 0 ? (
                  <button type="button" onClick={onAdd} style={PRIMARY_BUTTON}>{copy.addSecretButton}</button>
                ) : (
                  <button
                    type="button"
                    data-secret-btn="secondary"
                    onClick={() => {
                      setCategory("all");
                      setQuery("");
                    }}
                    style={SECONDARY_BUTTON}
                  >
                    {copy.clearFiltersButton}
                  </button>
                )}
              </div>
            )}
          </>
        )}
      </section>
    </div>
  );
}
