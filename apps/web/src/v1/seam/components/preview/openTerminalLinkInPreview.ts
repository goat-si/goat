// The external-browser branch of v1 openTerminalLinkInPreview. GOAT 2 has no preview surface here.
export async function openTerminalLinkInPreview(input: {
  fallbackToBrowser: () => void;
  [key: string]: unknown;
}): Promise<void> {
  input.fallbackToBrowser();
}
