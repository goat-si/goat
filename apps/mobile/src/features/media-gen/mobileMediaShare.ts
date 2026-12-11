import type { EnvironmentId } from "@goat2/contracts";
import type { MediaLibraryItem } from "@goat2/client";
import { PEN_HTTP_HOST } from "../../connection/penHttpTunnel";
import { downloadAndShareAttachment } from "../../lib/attachmentDownload";

export async function shareMobileMedia(
  environmentId: EnvironmentId,
  item: MediaLibraryItem,
): Promise<void> {
  if (!item.url) throw new Error("Media unavailable");
  await downloadAndShareAttachment({
    url: `http://${PEN_HTTP_HOST}${item.url}`,
    attachment: { name: item.fileName, mimeType: item.mimeType },
    environmentId,
    signal: new AbortController().signal,
  });
}
