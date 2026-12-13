// Stack.tsx sets these on the legal document route at app start; the route screen and its WebView
// load only when that route opens.
import { useNavigation } from "@react-navigation/native";
import { useSafeGT } from "../../../i18n/safeGT";
import { tryOpenExternalUrl } from "../../../lib/openExternalUrl";
import { SheetCloseButton } from "../../../components/ui/SheetHeader";
import { IconButton } from "../../../components/ui/IconButton";
import { isLegalDocumentUrl, LEGAL_URL } from "../lib/legal-document-url";

export function SettingsLegalDocumentCloseHeaderButton() {
  const gt = useSafeGT();
  const navigation = useNavigation();

  return (
    <SheetCloseButton
      accessibilityLabel={gt("Close legal document")}
      onClose={() => navigation.goBack()}
    />
  );
}

export function SettingsLegalDocumentExternalHeaderButton({
  externalUrl = LEGAL_URL,
}: {
  readonly externalUrl?: string;
}) {
  const gt = useSafeGT();
  const safeExternalUrl = isLegalDocumentUrl(externalUrl) ? externalUrl : LEGAL_URL;

  return (
    <IconButton
      accessibilityLabel={gt("Open legal documents in external browser")}
      icon="safari"
      onPress={() => void tryOpenExternalUrl(safeExternalUrl)}
    />
  );
}
