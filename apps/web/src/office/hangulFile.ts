// Whether a file is a Hangul document, read from its bytes before any engine is downloaded. The name proves nothing: a .hwp file can
// hold HWPX and the other way round, and rhwp opens both.
import JSZip from "jszip";
import { isCompoundOfficeFile } from "./officeEncryptedStreams";
import { checkOfficeZipDirectory } from "./officeZipDirectory";
import { PreviewError } from "./previewFailure";

const HWP3_SIGNATURE = "HWP Document File V3.";
const HWP5_SIGNATURE = "HWP Document File";
/** Streams of a compound file start on a 64 byte boundary after the 512 byte header. */
const STREAM_ALIGNMENT = 64;

function textAt(bytes: Uint8Array, offset: number, text: string): boolean {
  for (let index = 0; index < text.length; index++) {
    if (bytes[offset + index] !== text.charCodeAt(index)) return false;
  }
  return true;
}

async function isHwpx(bytes: ArrayBuffer): Promise<boolean> {
  const archive = await JSZip.loadAsync(bytes);
  if (archive.file("Contents/content.hpf")) return true;
  const type = archive.file("mimetype");
  return type !== null && (await type.async("string")).trim() === "application/hwp+zip";
}

export async function checkHangulFile(bytes: ArrayBuffer): Promise<void> {
  const data = new Uint8Array(bytes);
  if (textAt(data, 0, HWP3_SIGNATURE)) return;
  if (isCompoundOfficeFile(bytes)) {
    for (let offset = 512; offset < data.length; offset += STREAM_ALIGNMENT) {
      if (textAt(data, offset, HWP5_SIGNATURE)) return;
    }
  } else if (data[0] === 0x50 && data[1] === 0x4b) {
    // The same limits on entries and expansion as a Word file.
    checkOfficeZipDirectory(bytes, "docx");
    if (await isHwpx(bytes)) return;
  }
  throw new PreviewError({ code: "hangul-invalid" });
}
