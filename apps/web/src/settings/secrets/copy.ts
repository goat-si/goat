import { t, type WebLocale } from "../../i18n/index.ts";
import type { SecretNameValidationError, SecretScope, SecretScopeFilter, SecretSourceKind } from "./types.ts";

export interface SecretsCopy {
  readonly pageTitle: string;
  readonly pageSubtitle: string;
  readonly addSecretButton: string;
  readonly closeFormButton: string;
  readonly safetyTitle: string;
  readonly safetyBody: string;
  readonly agentAccessTitle: string;
  readonly agentAccessBody: string;
  readonly searchLabel: string;
  readonly searchPlaceholder: string;
  readonly scopeFilterLabel: string;
  readonly scopes: Readonly<Record<SecretScopeFilter, string>>;
  readonly sources: Readonly<Record<SecretSourceKind, string>>;
  readonly loadingLabel: string;
  readonly retryButton: string;
  readonly disconnectedTitle: string;
  readonly disconnectedBody: string;
  readonly unavailableTitle: string;
  readonly unavailableBody: string;
  readonly errorTitle: string;
  readonly errorBody: string;
  readonly emptyTitle: string;
  readonly emptyBody: string;
  readonly filteredEmptyTitle: string;
  readonly filteredEmptyBody: string;
  readonly clearFiltersButton: string;
  readonly summaryTotalLabel: string;
  readonly summaryVaultLabel: string;
  readonly summaryReferenceLabel: string;
  readonly summaryDomainsLabel: string;
  readonly createTitle: string;
  readonly createSubtitle: string;
  readonly nameLabel: string;
  readonly namePlaceholder: string;
  readonly nameHint: string;
  readonly scopeLabel: string;
  readonly domainLabel: string;
  readonly domainPlaceholder: string;
  readonly descriptionLabel: string;
  readonly descriptionPlaceholder: string;
  readonly valueLabel: string;
  readonly valuePlaceholder: string;
  readonly valueWriteOnlyHint: string;
  readonly saveSecretButton: string;
  readonly savingSecretButton: string;
  readonly cancelButton: string;
  readonly maskLabel: string;
  readonly createdLabel: string;
  readonly rotatedLabel: string;
  readonly notRotatedLabel: string;
  readonly domainMetaLabel: string;
  readonly rotateButton: string;
  readonly rotateInputLabel: string;
  readonly rotateInputPlaceholder: string;
  readonly saveRotationButton: string;
  readonly savingRotationButton: string;
  readonly revokeButton: string;
  readonly revokeConfirmPrompt: (name: string) => string;
  readonly confirmRevokeButton: string;
  readonly revokingButton: string;
  readonly statusCreated: (name: string) => string;
  readonly statusRotated: (name: string) => string;
  readonly statusRevoked: (name: string) => string;
  readonly nameValidation: Readonly<Record<SecretNameValidationError, string>>;
  readonly valueRequiredError: string;
  readonly domainInvalidError: string;
  readonly genericSaveError: string;
  readonly genericRotateError: string;
  readonly genericRevokeError: string;
}

export function getSecretsCopy(locale: WebLocale): SecretsCopy {
  return {
    pageTitle: t("settings.secrets.pageTitle", undefined, locale),
    pageSubtitle: t("settings.secrets.pageSubtitle", undefined, locale),
    addSecretButton: t("settings.secrets.addSecretButton", undefined, locale),
    closeFormButton: t("settings.secrets.closeFormButton", undefined, locale),
    safetyTitle: t("settings.secrets.safetyTitle", undefined, locale),
    safetyBody: t("settings.secrets.safetyBody", undefined, locale),
    agentAccessTitle: t("settings.secrets.agentAccessTitle", undefined, locale),
    agentAccessBody: t("settings.secrets.agentAccessBody", undefined, locale),
    searchLabel: t("settings.secrets.searchLabel", undefined, locale),
    searchPlaceholder: t("settings.secrets.searchPlaceholder", undefined, locale),
    scopeFilterLabel: t("settings.secrets.scopeFilterLabel", undefined, locale),
    scopes: {
      all: t("settings.secrets.scopes.all", undefined, locale),
      global: t("settings.secrets.scopes.global", undefined, locale),
      project: t("settings.secrets.scopes.project", undefined, locale),
      provider: t("settings.secrets.scopes.provider", undefined, locale),
      mcp: t("settings.secrets.scopes.mcp", undefined, locale),
      webhook: t("settings.secrets.scopes.webhook", undefined, locale),
    },
    sources: {
      local_vault: t("settings.secrets.sources.localVault", undefined, locale),
      secret_reference: t("settings.secrets.sources.secretReference", undefined, locale),
    },
    loadingLabel: t("settings.secrets.loadingLabel", undefined, locale),
    retryButton: t("settings.secrets.retryButton", undefined, locale),
    disconnectedTitle: t("settings.secrets.disconnectedTitle", undefined, locale),
    disconnectedBody: t("settings.secrets.disconnectedBody", undefined, locale),
    unavailableTitle: t("settings.secrets.unavailableTitle", undefined, locale),
    unavailableBody: t("settings.secrets.unavailableBody", undefined, locale),
    errorTitle: t("settings.secrets.errorTitle", undefined, locale),
    errorBody: t("settings.secrets.errorBody", undefined, locale),
    emptyTitle: t("settings.secrets.emptyTitle", undefined, locale),
    emptyBody: t("settings.secrets.emptyBody", undefined, locale),
    filteredEmptyTitle: t("settings.secrets.filteredEmptyTitle", undefined, locale),
    filteredEmptyBody: t("settings.secrets.filteredEmptyBody", undefined, locale),
    clearFiltersButton: t("settings.secrets.clearFiltersButton", undefined, locale),
    summaryTotalLabel: t("settings.secrets.summaryTotalLabel", undefined, locale),
    summaryVaultLabel: t("settings.secrets.summaryVaultLabel", undefined, locale),
    summaryReferenceLabel: t("settings.secrets.summaryReferenceLabel", undefined, locale),
    summaryDomainsLabel: t("settings.secrets.summaryDomainsLabel", undefined, locale),
    createTitle: t("settings.secrets.createTitle", undefined, locale),
    createSubtitle: t("settings.secrets.createSubtitle", undefined, locale),
    nameLabel: t("settings.secrets.nameLabel", undefined, locale),
    namePlaceholder: t("settings.secrets.namePlaceholder", undefined, locale),
    nameHint: t("settings.secrets.nameHint", undefined, locale),
    scopeLabel: t("settings.secrets.scopeLabel", undefined, locale),
    domainLabel: t("settings.secrets.domainLabel", undefined, locale),
    domainPlaceholder: t("settings.secrets.domainPlaceholder", undefined, locale),
    descriptionLabel: t("settings.secrets.descriptionLabel", undefined, locale),
    descriptionPlaceholder: t("settings.secrets.descriptionPlaceholder", undefined, locale),
    valueLabel: t("settings.secrets.valueLabel", undefined, locale),
    valuePlaceholder: t("settings.secrets.valuePlaceholder", undefined, locale),
    valueWriteOnlyHint: t("settings.secrets.valueWriteOnlyHint", undefined, locale),
    saveSecretButton: t("settings.secrets.saveSecretButton", undefined, locale),
    savingSecretButton: t("settings.secrets.savingSecretButton", undefined, locale),
    cancelButton: t("settings.secrets.cancelButton", undefined, locale),
    maskLabel: t("settings.secrets.maskLabel", undefined, locale),
    createdLabel: t("settings.secrets.createdLabel", undefined, locale),
    rotatedLabel: t("settings.secrets.rotatedLabel", undefined, locale),
    notRotatedLabel: t("settings.secrets.notRotatedLabel", undefined, locale),
    domainMetaLabel: t("settings.secrets.domainMetaLabel", undefined, locale),
    rotateButton: t("settings.secrets.rotateButton", undefined, locale),
    rotateInputLabel: t("settings.secrets.rotateInputLabel", undefined, locale),
    rotateInputPlaceholder: t("settings.secrets.rotateInputPlaceholder", undefined, locale),
    saveRotationButton: t("settings.secrets.saveRotationButton", undefined, locale),
    savingRotationButton: t("settings.secrets.savingRotationButton", undefined, locale),
    revokeButton: t("settings.secrets.revokeButton", undefined, locale),
    revokeConfirmPrompt: (name: string) => t("settings.secrets.revokeConfirmPrompt", { name }, locale),
    confirmRevokeButton: t("settings.secrets.confirmRevokeButton", undefined, locale),
    revokingButton: t("settings.secrets.revokingButton", undefined, locale),
    statusCreated: (name: string) => t("settings.secrets.statusCreated", { name }, locale),
    statusRotated: (name: string) => t("settings.secrets.statusRotated", { name }, locale),
    statusRevoked: (name: string) => t("settings.secrets.statusRevoked", { name }, locale),
    nameValidation: {
      empty: t("settings.secrets.nameValidation.empty", undefined, locale),
      path_separator: t("settings.secrets.nameValidation.pathSeparator", undefined, locale),
      control_char: t("settings.secrets.nameValidation.controlChar", undefined, locale),
      reserved_segment: t("settings.secrets.nameValidation.reservedSegment", undefined, locale),
      too_long: t("settings.secrets.nameValidation.tooLong", undefined, locale),
    },
    valueRequiredError: t("settings.secrets.valueRequiredError", undefined, locale),
    domainInvalidError: t("settings.secrets.domainInvalidError", undefined, locale),
    genericSaveError: t("settings.secrets.genericSaveError", undefined, locale),
    genericRotateError: t("settings.secrets.genericRotateError", undefined, locale),
    genericRevokeError: t("settings.secrets.genericRevokeError", undefined, locale),
  };
}

export function getScopeLabel(copy: SecretsCopy, scope: SecretScope): string {
  return copy.scopes[scope];
}
