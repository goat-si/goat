import { prepareOffice } from "./officeArchive";
import { isCompoundOfficeFile } from "./officeEncryptedStreams";
import { decryptOffice } from "./officeEncryption";
import type { OfficeWorkerRequest, OfficeWorkerResult } from "./officePreviewProtocol";
import { previewUnlock } from "./previewUnlock";

function reply(result: OfficeWorkerResult) {
  self.postMessage(result, { transfer: "bytes" in result ? [result.bytes] : [] });
}

async function handle(
  input: Exclude<OfficeWorkerRequest, { readonly type: "unlock" }>,
  password?: string,
) {
  const bytes = isCompoundOfficeFile(input.bytes)
    ? decryptOffice(input.bytes, password)
    : input.bytes;
  reply({ type: input.kind, ...(await prepareOffice(bytes, input.kind)) });
}

const receive = previewUnlock(handle, reply, "parse-failed");
self.addEventListener("message", (event: MessageEvent<OfficeWorkerRequest>) => {
  void receive(event.data);
});
