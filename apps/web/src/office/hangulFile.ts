// Whether a file is a Hangul document, read from its bytes before any engine is downloaded. The name proves nothing: a .hwp file can
// hold HWPX and the other way round, and rhwp opens both.
import JSZip from "jszip";
import { SaxesParser } from "saxes";
import { isCompoundOfficeFile, readRootStreams } from "./officeEncryptedStreams";
import { checkOfficeZipDirectory } from "./officeZipDirectory";
import { PreviewError } from "./previewFailure";

const HWP3_SIGNATURE = "HWP Document File V3.";
const HWP5_SIGNATURE = "HWP Document File";
/** HWP 5 describes itself in this stream of the compound file. */
const HWP5_HEADER_BYTES = 256;

function textAt(bytes: Uint8Array, offset: number, text: string): boolean {
  for (let index = 0; index < text.length; index++) {
    if (bytes[offset + index] !== text.charCodeAt(index)) return false;
  }
  return true;
}

function isHwp5(bytes: ArrayBuffer): boolean {
  try {
    const [header] = readRootStreams(bytes, ["FileHeader"], ([size]) => {
      if (size === undefined || size < HWP5_HEADER_BYTES || size > 64 * 1024) throw new PreviewError({ code: "hangul-invalid" });
    });
    return header !== undefined && textAt(header, 0, HWP5_SIGNATURE);
  } catch {
    // The reader is shared with Office files and speaks of those.
    return false;
  }
}

function isWellFormed(xml: string): boolean {
  let sound = true;
  const parser = new SaxesParser();
  parser.on("error", () => {
    sound = false;
  });
  try {
    parser.write(xml).close();
  } catch {
    return false;
  }
  return sound;
}

async function isHwpx(archive: JSZip): Promise<boolean> {
  const type = await archive.file("mimetype")?.async("string");
  if (type !== undefined) return type.trim() === "application/hwp+zip";
  // Some tools leave the type out. The package file then has to name Hancom's format.
  const manifest = await archive.file("Contents/content.hpf")?.async("string");
  return manifest?.includes("http://www.hancom.co.kr/hwpml/") ?? false;
}

/** rhwp opens a damaged section as blank pages and says nothing, so damage is found here. */
async function hasSoundSections(archive: JSZip): Promise<boolean> {
  const manifest = await archive.file("META-INF/manifest.xml")?.async("string");
  if (manifest?.includes("encryption-data")) return true;
  for (const section of archive.file(/^Contents\/section\d+\.xml$/)) {
    if (!isWellFormed(await section.async("string"))) return false;
  }
  return true;
}

export async function checkHangulFile(bytes: ArrayBuffer): Promise<void> {
  const data = new Uint8Array(bytes);
  if (textAt(data, 0, HWP3_SIGNATURE)) return;
  if (isCompoundOfficeFile(bytes)) {
    if (isHwp5(bytes)) return;
  } else if (data[0] === 0x50 && data[1] === 0x4b) {
    // The same limits on entries and expansion as a Word file.
    checkOfficeZipDirectory(bytes, "docx");
    const archive = await JSZip.loadAsync(bytes);
    if ((await isHwpx(archive)) && (await hasSoundSections(archive))) return;
  }
  throw new PreviewError({ code: "hangul-invalid" });
}
