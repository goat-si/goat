import type { WebLocale } from "../../i18n/index.ts";
import type { SecretNameValidationError, SecretScope, SecretScopeFilter, SecretSourceKind } from "./types.ts";

export interface SecretsCopy {
  readonly pageTitle: string;
  readonly pageSubtitle: string;
  readonly addSecretButton: string;
  readonly closeFormButton: string;
  readonly safetyTitle: string;
  readonly safetyBody: string;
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

const EN_COPY: SecretsCopy = {
  pageTitle: "Secrets",
  pageSubtitle: "Store API keys, tokens, and credentials by scope and domain. Saved values are write-only.",
  addSecretButton: "Add secret",
  closeFormButton: "Close",
  safetyTitle: "Write-only protection",
  safetyBody:
    "Secret values are encrypted on the host and never displayed or copied after saving. Agents only receive scoped runtime access when a policy allows it.",
  searchLabel: "Search secrets",
  searchPlaceholder: "Filter by name, domain, or project",
  scopeFilterLabel: "Filter secrets by scope",
  scopes: {
    all: "All",
    global: "Global",
    project: "Project",
    provider: "Provider",
    mcp: "MCP",
    webhook: "Webhook",
  },
  sources: {
    local_vault: "Local vault",
    secret_reference: "Secret reference",
  },
  loadingLabel: "Loading secrets",
  retryButton: "Try again",
  disconnectedTitle: "Host not connected",
  disconnectedBody: "Connect to your GOAT host to view or manage stored secrets.",
  unavailableTitle: "Secrets management unavailable on this host",
  unavailableBody:
    "The connected host does not expose the secrets store command yet. Update or restart the host, then try again.",
  errorTitle: "Could not load secrets",
  errorBody: "The host returned an unexpected error while loading secrets. Try again.",
  emptyTitle: "No secrets stored yet",
  emptyBody:
    "Add scoped credentials for providers, MCP servers, webhooks, or projects without placing raw tokens in prompts or config files.",
  filteredEmptyTitle: "No matching secrets",
  filteredEmptyBody: "No secrets match the selected scope and search query.",
  clearFiltersButton: "Clear filters",
  summaryTotalLabel: "Total secrets",
  summaryVaultLabel: "Local vault",
  summaryReferenceLabel: "References",
  summaryDomainsLabel: "Domains",
  createTitle: "New secret",
  createSubtitle: "Values are cleared from this form as soon as they are saved.",
  nameLabel: "Secret name",
  namePlaceholder: "api-deploy-token",
  nameHint: "Letters, numbers, dashes, dots, or underscores. Path separators are not allowed.",
  scopeLabel: "Scope",
  domainLabel: "Domain or target",
  domainPlaceholder: "api.example.com",
  descriptionLabel: "Description (optional)",
  descriptionPlaceholder: "Used for outbound release checks",
  valueLabel: "Secret value",
  valuePlaceholder: "Paste write-only value",
  valueWriteOnlyHint: "Copy and cut are disabled on secret fields. You will not be able to view this value again.",
  saveSecretButton: "Save secret",
  savingSecretButton: "Saving...",
  cancelButton: "Cancel",
  maskLabel: "Write-only masked value",
  createdLabel: "Created",
  rotatedLabel: "Last rotated",
  notRotatedLabel: "Not rotated",
  domainMetaLabel: "Domain",
  rotateButton: "Rotate",
  rotateInputLabel: "New secret value",
  rotateInputPlaceholder: "Enter replacement value",
  saveRotationButton: "Save new value",
  savingRotationButton: "Rotating...",
  revokeButton: "Revoke",
  revokeConfirmPrompt: (name) =>
    `Revoke "${name}"? Any integration or routine using this secret will stop authenticating immediately.`,
  confirmRevokeButton: "Confirm revoke",
  revokingButton: "Revoking...",
  statusCreated: (name) => `Saved secret "${name}".`,
  statusRotated: (name) => `Rotated secret "${name}".`,
  statusRevoked: (name) => `Revoked secret "${name}".`,
  nameValidation: {
    empty: "Enter a secret name.",
    path_separator: "Secret names cannot contain / or \\.",
    control_char: "Secret names cannot contain control characters.",
    reserved_segment: "Choose a name other than . or ..",
    too_long: "Secret name must be 128 characters or fewer.",
  },
  valueRequiredError: "Enter a secret value.",
  domainInvalidError: "Domain or target cannot contain spaces.",
  genericSaveError: "Could not save secret. Your input is still here so you can try again.",
  genericRotateError: "Could not rotate secret. Try again.",
  genericRevokeError: "Could not revoke secret. Try again.",
};

const KO_COPY: SecretsCopy = {
  pageTitle: "시크릿",
  pageSubtitle: "API 키와 토큰을 범위 및 도메인별로 안전하게 보관해요. 저장한 값은 다시 표시되지 않아요.",
  addSecretButton: "시크릿 추가",
  closeFormButton: "닫기",
  safetyTitle: "쓰기 전용 보호",
  safetyBody:
    "시크릿 값은 호스트에 암호화해 저장하며 저장 후에는 화면에 표시하거나 복사할 수 없어요. 에이전트에는 허용된 범위 내에서만 전달돼요.",
  searchLabel: "시크릿 검색",
  searchPlaceholder: "이름, 도메인 또는 프로젝트로 검색",
  scopeFilterLabel: "범위별 시크릿 필터",
  scopes: {
    all: "전체",
    global: "전역",
    project: "프로젝트",
    provider: "프로바이더",
    mcp: "MCP",
    webhook: "웹훅",
  },
  sources: {
    local_vault: "로컬 보관함",
    secret_reference: "시크릿 참조",
  },
  loadingLabel: "시크릿 불러오는 중",
  retryButton: "다시 시도",
  disconnectedTitle: "호스트에 연결되지 않았어요",
  disconnectedBody: "저장된 시크릿을 보거나 관리하려면 GOAT 호스트에 연결해 주세요.",
  unavailableTitle: "이 호스트에서는 시크릿 관리를 사용할 수 없어요",
  unavailableBody:
    "연결된 호스트가 아직 시크릿 목록 명령을 지원하지 않아요. 호스트를 업데이트하거나 다시 시작한 뒤 시도해 주세요.",
  errorTitle: "시크릿을 불러오지 못했어요",
  errorBody: "시크릿을 불러오는 중 호스트 오류가 발생했어요. 다시 시도해 주세요.",
  emptyTitle: "아직 저장한 시크릿이 없어요",
  emptyBody:
    "프롬프트나 설정 파일에 토큰을 직접 적지 않고도 프로바이더, MCP 서버, 웹훅, 프로젝트용 자격 증명을 관리할 수 있어요.",
  filteredEmptyTitle: "조건에 맞는 시크릿이 없어요",
  filteredEmptyBody: "선택한 범위와 검색어에 일치하는 항목이 없어요.",
  clearFiltersButton: "필터 초기화",
  summaryTotalLabel: "전체 시크릿",
  summaryVaultLabel: "로컬 보관함",
  summaryReferenceLabel: "외부 참조",
  summaryDomainsLabel: "연결 도메인",
  createTitle: "새 시크릿 추가",
  createSubtitle: "저장하는 즉시 입력한 값은 폼에서 지워져요.",
  nameLabel: "시크릿 이름",
  namePlaceholder: "api-deploy-token",
  nameHint: "영문, 숫자, 하이픈, 점, 밑줄을 사용할 수 있어요. 경로 구분자(/, \\)는 쓸 수 없어요.",
  scopeLabel: "적용 범위",
  domainLabel: "도메인 또는 대상",
  domainPlaceholder: "api.example.com",
  descriptionLabel: "설명 (선택)",
  descriptionPlaceholder: "배포 상태 확인 요청에 사용",
  valueLabel: "시크릿 값",
  valuePlaceholder: "쓰기 전용 값 입력",
  valueWriteOnlyHint: "시크릿 입력 칸에서는 복사 및 잘라내기가 차단되며, 저장 후에는 다시 볼 수 없어요.",
  saveSecretButton: "시크릿 저장",
  savingSecretButton: "저장 중...",
  cancelButton: "취소",
  maskLabel: "쓰기 전용 마스킹 값",
  createdLabel: "생성일",
  rotatedLabel: "최근 교체",
  notRotatedLabel: "교체 기록 없음",
  domainMetaLabel: "도메인",
  rotateButton: "값 교체",
  rotateInputLabel: "새 시크릿 값",
  rotateInputPlaceholder: "교체할 새 값 입력",
  saveRotationButton: "새 값 저장",
  savingRotationButton: "교체 중...",
  revokeButton: "폐기",
  revokeConfirmPrompt: (name) =>
    `"${name}" 시크릿을 폐기할까요? 이 값을 쓰는 연동이나 루틴은 즉시 인증이 중단돼요.`,
  confirmRevokeButton: "폐기 확인",
  revokingButton: "폐기 중...",
  statusCreated: (name) => `"${name}" 시크릿을 저장했어요.`,
  statusRotated: (name) => `"${name}" 시크릿 값을 교체했어요.`,
  statusRevoked: (name) => `"${name}" 시크릿을 폐기했어요.`,
  nameValidation: {
    empty: "시크릿 이름을 입력해 주세요.",
    path_separator: "시크릿 이름에 / 또는 \\를 넣을 수 없어요.",
    control_char: "시크릿 이름에 제어 문자를 넣을 수 없어요.",
    reserved_segment: ". 또는 .. 이외의 이름을 입력해 주세요.",
    too_long: "시크릿 이름은 128자 이하로 입력해 주세요.",
  },
  valueRequiredError: "시크릿 값을 입력해 주세요.",
  domainInvalidError: "도메인 또는 대상에는 공백을 넣을 수 없어요.",
  genericSaveError: "시크릿을 저장하지 못했어요. 입력한 내용은 그대로 남아 있으니 다시 시도해 주세요.",
  genericRotateError: "시크릿 값을 교체하지 못했어요. 다시 시도해 주세요.",
  genericRevokeError: "시크릿을 폐기하지 못했어요. 다시 시도해 주세요.",
};

export function getSecretsCopy(locale: WebLocale): SecretsCopy {
  return locale === "ko" ? KO_COPY : EN_COPY;
}

export function getScopeLabel(copy: SecretsCopy, scope: SecretScope): string {
  return copy.scopes[scope];
}
