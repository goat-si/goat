// Stack.tsx sets these on the legal document route at app start; the route screen and its WebView
// load only when that route opens.
import { useNavigation } from "@react-navigation/native";
import { tryOpenExternalUrl } from "../../../lib/openExternalUrl";
import { SheetCloseButton } from "../../../components/ui/SheetHeader";
import { IconButton } from "../../../components/ui/IconButton";
import { isLegalDocumentUrl, LEGAL_URL } from "../lib/legal-document-url";

export function SettingsLegalDocumentCloseHeaderButton() {
  const navigation = useNavigation();

  return (
    <SheetCloseButton
      accessibilityLabel="Close legal document"
      onClose={() => navigation.goBack()}
    />
  );
}

export function SettingsLegalDocumentExternalHeaderButton({
  externalUrl = LEGAL_URL,
}: {
  readonly externalUrl?: string;
}) {
  const safeExternalUrl = isLegalDocumentUrl(externalUrl) ? externalUrl : LEGAL_URL;

  return (
    <IconButton
      accessibilityLabel="Open legal documents in external browser"
      icon="safari"
      onPress={() => void tryOpenExternalUrl(safeExternalUrl)}
    />
  );
}
