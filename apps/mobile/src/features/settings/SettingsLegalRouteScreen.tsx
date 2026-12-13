import { useSafeGT } from "../../i18n/safeGT";
import { SettingsLegalDocumentRouteScreen } from "./components/SettingsLegalDocumentRouteScreen";
import { LEGAL_URL } from "./lib/legal-document-url";

export function SettingsLegalRouteScreen() {
  const gt = useSafeGT();
  return <SettingsLegalDocumentRouteScreen documentName={gt("Legal")} documentUrl={LEGAL_URL} />;
}
