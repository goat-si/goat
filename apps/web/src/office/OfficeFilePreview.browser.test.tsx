import { cbc } from "@noble/ciphers/aes.js";
import { sha256 } from "@noble/hashes/sha2.js";
import JSZip from "jszip";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest";
import { commands } from "vitest/browser";
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { OfficeFilePreview } from "../components/files/OfficeFilePreview.tsx";
import { V1I18n } from "../i18n.tsx";

declare module "vitest/browser" {
  interface BrowserCommands {
    startOfficeExfilTrap: () => Promise<{ readonly tcpPort: number; readonly udpPort: number }>;
    serveBinaryExfilFixture: (
      name: string,
      ext: string,
      base64: string,
      contentType: string,
    ) => Promise<string>;
    readOfficeExfilTrap: () => Promise<{
      readonly tcp: number;
      readonly udp: number;
      readonly lines: readonly string[];
    }>;
    resetOfficeExfilTrap: () => Promise<void>;
    stopOfficeExfilTrap: () => Promise<void>;
  }
}

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let ports: { readonly tcpPort: number; readonly udpPort: number };
let cleanup: (() => void) | null = null;
let testLayoutStyle: HTMLStyleElement | null = null;
const blobUrls: string[] = [];

beforeAll(async () => {
  ports = await commands.startOfficeExfilTrap();
  // vitest.config.ts omits @tailwindcss/vite; provide the layout utilities used by the viewers' flex containers.
  const style = document.createElement("style");
  style.textContent =
    ".flex{display:flex}.flex-col{flex-direction:column}.flex-1{flex:1 1 0%}.min-h-0{min-height:0}.min-w-0{min-width:0}.shrink-0{flex-shrink:0}.relative{position:relative}.absolute{position:absolute}.sticky{position:sticky}.inset-0{inset:0}.left-0{left:0}.top-0{top:0}.size-full{width:100%;height:100%}.block{display:block}.overflow-auto{overflow:auto}.h-9{height:2.25rem}.h-10{height:2.5rem}.text-transparent{color:transparent}.sr-only{position:absolute;width:1px;height:1px;overflow:hidden;clip:rect(0,0,0,0)}";
  document.head.append(style);
  testLayoutStyle = style;
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  while (blobUrls.length > 0) {
    const url = blobUrls.pop();
    if (url) URL.revokeObjectURL(url);
  }
});

afterAll(async () => {
  testLayoutStyle?.remove();
  testLayoutStyle = null;
  await commands.stopOfficeExfilTrap();
});

function bytesToBase64(bytes: Uint8Array): string {
  const chunks: string[] = [];
  for (let i = 0; i < bytes.length; i += 0x8000) {
    chunks.push(String.fromCharCode(...bytes.subarray(i, i + 0x8000)));
  }
  return btoa(chunks.join(""));
}

const encoder = new TextEncoder();

async function makeZipBytes(
  entries: Record<string, string | Uint8Array>,
  compression: "DEFLATE" | "STORE" = "DEFLATE",
): Promise<Uint8Array> {
  const zip = new JSZip();
  for (const [name, value] of Object.entries(entries)) {
    zip.file(name, value);
  }
  return await zip.generateAsync({ type: "uint8array", compression });
}

function toBlobUrl(bytes: Uint8Array, mime: string): string {
  const copy = new Uint8Array(bytes.byteLength);
  copy.set(bytes);
  const url = URL.createObjectURL(new Blob([copy], { type: mime }));
  blobUrls.push(url);
  return url;
}

function buildSampleDocx(
  extraEntries: Record<string, string | Uint8Array> = {},
): Promise<Uint8Array> {
  return makeZipBytes({
    "[Content_Types].xml":
      '<?xml version="1.0" encoding="UTF-8"?>' +
      '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">' +
      '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>' +
      '<Default Extension="xml" ContentType="application/xml"/>' +
      '<Default Extension="svg" ContentType="image/svg+xml"/>' +
      '<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>' +
      "</Types>",
    "_rels/.rels":
      '<?xml version="1.0" encoding="UTF-8"?>' +
      '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">' +
      '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>' +
      "</Relationships>",
    "word/_rels/document.xml.rels":
      '<?xml version="1.0" encoding="UTF-8"?>' +
      '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">' +
      '<Relationship Id="rLink1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="https://example.com/q4" TargetMode="External"/>' +
      "</Relationships>",
    "word/document.xml":
      '<?xml version="1.0" encoding="UTF-8"?>' +
      '<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">' +
      "<w:body>" +
      '<w:p><w:r><w:rPr><w:b/><w:sz w:val="36"/></w:rPr><w:t>Quarterly Revenue Summary</w:t></w:r></w:p>' +
      '<w:p><w:r><w:t>Total Q4 growth reached 24% across regions.</w:t></w:r></w:p>' +
      '<w:p><w:hyperlink r:id="rLink1"><w:r><w:t>Open report</w:t></w:r></w:hyperlink></w:p>' +
      '<w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>' +
      "</w:body></w:document>",
    ...extraEntries,
  });
}

function buildSampleXlsx(
  extraEntries: Record<string, string | Uint8Array> = {},
): Promise<Uint8Array> {
  return makeZipBytes({
    "[Content_Types].xml":
      '<?xml version="1.0" encoding="UTF-8"?>' +
      '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">' +
      '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>' +
      '<Default Extension="xml" ContentType="application/xml"/>' +
      '<Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>' +
      '<Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>' +
      '<Override PartName="/xl/worksheets/sheet2.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>' +
      "</Types>",
    "_rels/.rels":
      '<?xml version="1.0" encoding="UTF-8"?>' +
      '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">' +
      '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>' +
      "</Relationships>",
    "xl/workbook.xml":
      '<?xml version="1.0" encoding="UTF-8"?>' +
      '<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">' +
      "<sheets>" +
      '<sheet name="Summary" sheetId="1" r:id="rId1"/>' +
      '<sheet name="Details" sheetId="2" r:id="rId2"/>' +
      "</sheets></workbook>",
    "xl/_rels/workbook.xml.rels":
      '<?xml version="1.0" encoding="UTF-8"?>' +
      '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">' +
      '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>' +
      '<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet2.xml"/>' +
      "</Relationships>",
    "xl/worksheets/sheet1.xml":
      '<?xml version="1.0" encoding="UTF-8"?>' +
      '<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>' +
      '<row r="1"><c r="A1" t="inlineStr"><is><t>Metric</t></is></c><c r="B1" t="inlineStr"><is><t>Value</t></is></c></row>' +
      '<row r="2"><c r="A2" t="inlineStr"><is><t>Revenue</t></is></c><c r="B2"><v>125000</v></c></row>' +
      "</sheetData></worksheet>",
    "xl/worksheets/sheet2.xml":
      '<?xml version="1.0" encoding="UTF-8"?>' +
      '<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>' +
      '<row r="1"><c r="A1" t="inlineStr"><is><t>Region</t></is></c><c r="B1" t="inlineStr"><is><t>APAC</t></is></c></row>' +
      "</sheetData></worksheet>",
    ...extraEntries,
  });
}

function buildSamplePptx(
  extraEntries: Record<string, string | Uint8Array> = {},
): Promise<Uint8Array> {
  const slideXml = (title: string, fillHex: string) =>
    '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>' +
    '<p:sld xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main">' +
    `<p:cSld><p:bg><p:bgPr><a:solidFill><a:srgbClr val="${fillHex}"/></a:solidFill><a:effectLst/></p:bgPr></p:bg>` +
    '<p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>' +
    '<p:sp><p:nvSpPr><p:cNvPr id="2" name="Title"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr>' +
    '<p:spPr><a:xfrm><a:off x="685800" y="914400"/><a:ext cx="7772400" cy="1470025"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:solidFill><a:srgbClr val="1D4ED8"/></a:solidFill></p:spPr>' +
    `<p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:rPr lang="en-US" sz="3600" b="1"><a:solidFill><a:srgbClr val="FFFFFF"/></a:solidFill></a:rPr><a:t>${title}</a:t></a:r></a:p></p:txBody>` +
    "</p:sp></p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sld>";

  return makeZipBytes({
    "[Content_Types].xml":
      '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>' +
      '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">' +
      '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>' +
      '<Default Extension="xml" ContentType="application/xml"/>' +
      '<Override PartName="/ppt/presentation.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml"/>' +
      '<Override PartName="/ppt/slideMasters/slideMaster1.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slideMaster+xml"/>' +
      '<Override PartName="/ppt/slideLayouts/slideLayout1.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slideLayout+xml"/>' +
      '<Override PartName="/ppt/theme/theme1.xml" ContentType="application/vnd.openxmlformats-officedocument.theme+xml"/>' +
      '<Override PartName="/ppt/slides/slide1.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slide+xml"/>' +
      '<Override PartName="/ppt/slides/slide2.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slide+xml"/>' +
      '<Override PartName="/ppt/notesSlides/notesSlide1.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.notesSlide+xml"/>' +
      "</Types>",
    "_rels/.rels":
      '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>' +
      '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">' +
      '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="ppt/presentation.xml"/>' +
      "</Relationships>",
    "ppt/presentation.xml":
      '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>' +
      '<p:presentation xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main">' +
      '<p:sldMasterIdLst><p:sldMasterId id="2147483648" r:id="rIdMaster1"/></p:sldMasterIdLst>' +
      '<p:sldIdLst><p:sldId id="256" r:id="rId1"/><p:sldId id="257" r:id="rId2"/></p:sldIdLst>' +
      '<p:sldSz cx="9144000" cy="6858000" type="screen4x3"/><p:notesSz cx="6858000" cy="9144000"/>' +
      "</p:presentation>",
    "ppt/_rels/presentation.xml.rels":
      '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>' +
      '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">' +
      '<Relationship Id="rIdMaster1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideMaster" Target="slideMasters/slideMaster1.xml"/>' +
      '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/>' +
      '<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide2.xml"/>' +
      "</Relationships>",
    "ppt/slideMasters/slideMaster1.xml":
      '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>' +
      '<p:sldMaster xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main">' +
      '<p:cSld><p:bg><p:bgPr><a:solidFill><a:srgbClr val="FFFFFF"/></a:solidFill><a:effectLst/></p:bgPr></p:bg><p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/></p:spTree></p:cSld>' +
      '<p:clrMap bg1="lt1" tx1="dk1" bg2="lt2" tx2="dk2" accent1="accent1" accent2="accent2" accent3="accent3" accent4="accent4" accent5="accent5" accent6="accent6" hlink="hlink" folHlink="folHlink"/>' +
      '<p:sldLayoutIdLst><p:sldLayoutId id="2147483649" r:id="rIdLayout1"/></p:sldLayoutIdLst>' +
      "</p:sldMaster>",
    "ppt/slideMasters/_rels/slideMaster1.xml.rels":
      '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>' +
      '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">' +
      '<Relationship Id="rIdLayout1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideLayout" Target="../slideLayouts/slideLayout1.xml"/>' +
      '<Relationship Id="rIdTheme1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/theme" Target="../theme/theme1.xml"/>' +
      "</Relationships>",
    "ppt/slideLayouts/slideLayout1.xml":
      '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>' +
      '<p:sldLayout xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" type="blank">' +
      '<p:cSld name="Blank"><p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/></p:spTree></p:cSld>' +
      '<p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sldLayout>',
    "ppt/slideLayouts/_rels/slideLayout1.xml.rels":
      '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>' +
      '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">' +
      '<Relationship Id="rIdMaster1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideMaster" Target="../slideMasters/slideMaster1.xml"/>' +
      "</Relationships>",
    "ppt/theme/theme1.xml":
      '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>' +
      '<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="Office">' +
      '<a:themeElements><a:clrScheme name="Office">' +
      '<a:dk1><a:srgbClr val="000000"/></a:dk1><a:lt1><a:srgbClr val="FFFFFF"/></a:lt1>' +
      '<a:dk2><a:srgbClr val="1F2937"/></a:dk2><a:lt2><a:srgbClr val="F3F4F6"/></a:lt2>' +
      '<a:accent1><a:srgbClr val="2563EB"/></a:accent1><a:accent2><a:srgbClr val="DC2626"/></a:accent2>' +
      '<a:accent3><a:srgbClr val="16A34A"/></a:accent3><a:accent4><a:srgbClr val="9333EA"/></a:accent4>' +
      '<a:accent5><a:srgbClr val="0891B2"/></a:accent5><a:accent6><a:srgbClr val="EA580C"/></a:accent6>' +
      '<a:hlink><a:srgbClr val="2563EB"/></a:hlink><a:folHlink><a:srgbClr val="7C3AED"/></a:folHlink>' +
      "</a:clrScheme>" +
      '<a:fontScheme name="Office"><a:majorFont><a:latin typeface="Calibri"/><a:ea typeface=""/><a:cs typeface=""/></a:majorFont><a:minorFont><a:latin typeface="Calibri"/><a:ea typeface=""/><a:cs typeface=""/></a:minorFont></a:fontScheme>' +
      '<a:fmtScheme name="Office"><a:fillStyleLst><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:fillStyleLst><a:lnStyleLst><a:ln w="6350"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:ln></a:lnStyleLst><a:effectStyleLst><a:effectStyle><a:effectLst/></a:effectStyle></a:effectStyleLst><a:bgFillStyleLst><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:bgFillStyleLst></a:fmtScheme>' +
      "</a:themeElements></a:theme>",
    "ppt/slides/slide1.xml": slideXml("Launch Roadmap", "F8FAFC"),
    "ppt/slides/_rels/slide1.xml.rels":
      '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>' +
      '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">' +
      '<Relationship Id="rLayout1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideLayout" Target="../slideLayouts/slideLayout1.xml"/>' +
      '<Relationship Id="rNotes1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/notesSlide" Target="../notesSlides/notesSlide1.xml"/>' +
      "</Relationships>",
    "ppt/slides/slide2.xml": slideXml("Quarterly Metrics", "EEF2FF"),
    "ppt/slides/_rels/slide2.xml.rels":
      '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>' +
      '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">' +
      '<Relationship Id="rLayout2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideLayout" Target="../slideLayouts/slideLayout1.xml"/>' +
      "</Relationships>",
    "ppt/notesSlides/notesSlide1.xml":
      '<?xml version="1.0" encoding="UTF-8"?>' +
      '<p:notes xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main">' +
      '<p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>' +
      '<p:sp><p:nvSpPr><p:cNvPr id="2" name="Notes"/><p:cNvSpPr/><p:nvPr><p:ph type="body"/></p:nvPr></p:nvSpPr><p:spPr/>' +
      "<p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:t>Mention Q1 milestone</a:t></a:r></a:p></p:txBody>" +
      "</p:sp></p:spTree></p:cSld></p:notes>",
    ...extraEntries,
  });
}

function buildAgileEncryptedPackage(plainZip: Uint8Array, password: string): Uint8Array {
  const SECTOR = 512;
  const FREE = 0xffffffff;
  const END_OF_CHAIN = 0xfffffffe;
  const FAT_SECT = 0xfffffffd;
  const utf16 = (s: string) => {
    const out = new Uint8Array(s.length * 2);
    const v = new DataView(out.buffer);
    for (let i = 0; i < s.length; i += 1) v.setUint16(i * 2, s.charCodeAt(i), true);
    return out;
  };
  const derive = (salt: Uint8Array, spin: number, blockKey: Uint8Array) => {
    const p = utf16(password);
    const init = new Uint8Array(salt.length + p.length);
    init.set(salt, 0);
    init.set(p, salt.length);
    let h = sha256(init);
    const iter = new Uint8Array(4 + h.length);
    const iv = new DataView(iter.buffer);
    for (let i = 0; i < spin; i += 1) {
      iv.setUint32(0, i, true);
      iter.set(h, 4);
      h = sha256(iter);
    }
    const fin = new Uint8Array(h.length + blockKey.length);
    fin.set(h, 0);
    fin.set(blockKey, h.length);
    return sha256(fin).subarray(0, 16);
  };
  const pad16 = (d: Uint8Array) => {
    const rem = d.length % 16;
    if (rem === 0) return d;
    const out = new Uint8Array(d.length + (16 - rem));
    out.set(d, 0);
    return out;
  };
  const kdSalt = new Uint8Array(16).fill(0x11);
  const keSalt = new Uint8Array(16).fill(0x22);
  const secretKey = new Uint8Array(16).fill(0x5a);
  const vInput = new Uint8Array(16).fill(0x33);
  const spin = 50;
  const encVIn = cbc(
    derive(keSalt, spin, new Uint8Array([0xfe, 0xa7, 0xd2, 0x76, 0x3b, 0x4b, 0x9e, 0x79])),
    keSalt,
    { disablePadding: true },
  ).encrypt(vInput);
  const encVVal = cbc(
    derive(keSalt, spin, new Uint8Array([0xd7, 0xaa, 0x0f, 0x6d, 0x30, 0x61, 0x34, 0x4e])),
    keSalt,
    { disablePadding: true },
  ).encrypt(pad16(sha256(vInput)));
  const encKey = cbc(
    derive(keSalt, spin, new Uint8Array([0x14, 0x6e, 0x0b, 0xe7, 0xab, 0xac, 0xd0, 0xd6])),
    keSalt,
    { disablePadding: true },
  ).encrypt(secretKey);

  const xml =
    `<?xml version="1.0" encoding="UTF-8"?>` +
    `<encryption xmlns="http://schemas.microsoft.com/office/2006/encryption" xmlns:p="http://schemas.microsoft.com/office/2006/keyEncryptor/password">` +
    `<keyData saltSize="16" blockSize="16" keyBits="128" hashSize="32" cipherAlgorithm="AES" cipherChaining="ChainingModeCBC" hashAlgorithm="SHA256" saltValue="${bytesToBase64(kdSalt)}"/>` +
    `<keyEncryptors><keyEncryptor uri="http://schemas.microsoft.com/office/2006/keyEncryptor/password">` +
    `<p:encryptedKey spinCount="${spin}" saltSize="16" blockSize="16" keyBits="128" hashSize="32" cipherAlgorithm="AES" cipherChaining="ChainingModeCBC" hashAlgorithm="SHA256" ` +
    `saltValue="${bytesToBase64(keSalt)}" encryptedVerifierHashInput="${bytesToBase64(encVIn)}" encryptedVerifierHashValue="${bytesToBase64(encVVal)}" encryptedKeyValue="${bytesToBase64(encKey)}"/>` +
    `</keyEncryptor></keyEncryptors></encryption>` +
    " ".repeat(4096);
  const xmlBytes = encoder.encode(xml);
  const info = new Uint8Array(8 + xmlBytes.length);
  const infoView = new DataView(info.buffer);
  infoView.setUint16(0, 4, true);
  infoView.setUint16(2, 4, true);
  infoView.setUint32(4, 0x40, true);
  info.set(xmlBytes, 8);

  const padded = pad16(plainZip);
  const pkg = new Uint8Array(8 + padded.length);
  const pkgView = new DataView(pkg.buffer);
  pkgView.setUint32(0, plainZip.length, true);
  pkgView.setUint32(4, 0, true);
  for (let off = 0, seg = 0; off < padded.length; off += 4096, seg += 1) {
    const chunk = padded.subarray(off, Math.min(off + 4096, padded.length));
    const ivIn = new Uint8Array(kdSalt.length + 4);
    ivIn.set(kdSalt, 0);
    new DataView(ivIn.buffer).setUint32(kdSalt.length, seg, true);
    const iv = sha256(ivIn).subarray(0, 16);
    pkg.set(cbc(secretKey, iv, { disablePadding: true }).encrypt(chunk), 8 + off);
  }

  const infoSectors = Math.max(8, Math.ceil(info.byteLength / SECTOR));
  const pkgSectors = Math.max(8, Math.ceil(pkg.byteLength / SECTOR));
  const totalSectors = 2 + infoSectors + pkgSectors;
  const out = new Uint8Array(SECTOR * (totalSectors + 1));
  const view = new DataView(out.buffer);
  view.setUint32(0, 0xd0cf11e0);
  view.setUint32(4, 0xa1b11ae1);
  view.setUint16(26, 3, true);
  view.setUint16(28, 0xfffe, true);
  view.setUint16(30, 9, true);
  view.setUint16(32, 6, true);
  view.setUint32(44, 1, true);
  view.setUint32(48, 1, true);
  view.setUint32(56, 4096, true);
  view.setUint32(60, END_OF_CHAIN, true);
  view.setUint32(68, END_OF_CHAIN, true);
  for (let o = 76; o < SECTOR; o += 4) view.setUint32(o, FREE, true);
  view.setUint32(76, 0, true);
  const fat = SECTOR;
  for (let id = 0; id < SECTOR / 4; id += 1) view.setUint32(fat + id * 4, FREE, true);
  view.setUint32(fat, FAT_SECT, true);
  view.setUint32(fat + 4, END_OF_CHAIN, true);
  for (let i = 0; i < infoSectors; i += 1) {
    const id = 2 + i;
    view.setUint32(fat + id * 4, i === infoSectors - 1 ? END_OF_CHAIN : id + 1, true);
  }
  const pkgStart = 2 + infoSectors;
  for (let i = 0; i < pkgSectors; i += 1) {
    const id = pkgStart + i;
    view.setUint32(fat + id * 4, i === pkgSectors - 1 ? END_OF_CHAIN : id + 1, true);
  }
  const dir = SECTOR * 2;
  const entry = (idx: number, name: string, type: number, start: number, size: number) => {
    const off = dir + idx * 128;
    for (let i = 0; i < name.length; i += 1) view.setUint16(off + i * 2, name.charCodeAt(i), true);
    view.setUint16(off + 64, (name.length + 1) * 2, true);
    view.setUint8(off + 66, type);
    view.setUint32(off + 68, FREE, true);
    view.setUint32(off + 72, FREE, true);
    view.setUint32(off + 76, FREE, true);
    view.setUint32(off + 116, start, true);
    view.setUint32(off + 120, size, true);
  };
  entry(0, "Root Entry", 5, END_OF_CHAIN, 0);
  view.setUint32(dir + 76, 1, true);
  entry(1, "EncryptionInfo", 2, 2, info.byteLength);
  view.setUint32(dir + 128 + 72, 2, true);
  entry(2, "EncryptedPackage", 2, pkgStart, pkg.byteLength);
  out.set(info, SECTOR * 3);
  out.set(pkg, SECTOR * (1 + pkgStart));
  return out;
}

function mountPreview(props: { src: string; name: string; kind: "docx" | "xlsx" | "pptx" }) {
  const container = document.createElement("div");
  container.style.width = "840px";
  container.style.height = "640px";
  container.style.display = "flex";
  container.style.flexDirection = "column";
  document.body.append(container);
  const root = createRoot(container);
  act(() => {
    root.render(
      <V1I18n>
        <OfficeFilePreview src={props.src} name={props.name} kind={props.kind} />
      </V1I18n>,
    );
  });
  cleanup = () => {
    act(() => root.unmount());
    container.remove();
  };
  return container;
}

function canvasHasNonUniformPixels(canvas: HTMLCanvasElement): boolean {
  if (canvas.width === 0 || canvas.height === 0) return false;
  const scratch = document.createElement("canvas");
  scratch.width = Math.min(canvas.width, 400);
  scratch.height = Math.min(canvas.height, 400);
  const ctx = scratch.getContext("2d", { willReadFrequently: true });
  if (!ctx) return false;
  ctx.drawImage(canvas, 0, 0, scratch.width, scratch.height);
  const data = ctx.getImageData(0, 0, scratch.width, scratch.height).data;
  const r0 = data[0];
  const g0 = data[1];
  const b0 = data[2];
  const a0 = data[3];
  for (let i = 4; i < data.length; i += 4) {
    if (data[i] !== r0 || data[i + 1] !== g0 || data[i + 2] !== b0 || data[i + 3] !== a0) {
      return true;
    }
  }
  return false;
}

describe("3-Office viewer real Chromium rendering and C4 zero-exfiltration", () => {
  it("renders DOCX pages onto canvas with selectable text and details", async () => {
    const src = toBlobUrl(
      await buildSampleDocx(),
      "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    );
    const container = mountPreview({ src, name: "report.docx", kind: "docx" });

    await expect
      .poll(() => {
        const canvas = container.querySelector<HTMLCanvasElement>("[data-office-pages] canvas");
        return canvas ? canvasHasNonUniformPixels(canvas) : false;
      }, { timeout: 30_000 })
      .toBe(true);

    await expect
      .poll(() => container.textContent ?? "", { timeout: 10_000 })
      .toContain("Quarterly Revenue Summary");
    expect(container.textContent).toContain("1 page");
    expect(container.textContent).toContain("Fit to width");
  }, 45_000);

  it("renders multi-sheet XLSX onto canvas and switches sheets via tabs", async () => {
    const src = toBlobUrl(
      await buildSampleXlsx(),
      "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
    );
    const container = mountPreview({ src, name: "metrics.xlsx", kind: "xlsx" });

    await expect
      .poll(() => {
        const canvas = container.querySelector<HTMLCanvasElement>('[role="grid"] canvas');
        return canvas ? canvasHasNonUniformPixels(canvas) : false;
      }, { timeout: 30_000 })
      .toBe(true);

    expect(container.textContent).toContain("2 sheets");
    const tabs = Array.from(container.querySelectorAll<HTMLButtonElement>('[role="tab"]'));
    expect(tabs.map((tab) => tab.textContent)).toEqual(["Summary", "Details"]);
    expect(tabs[0]?.getAttribute("aria-selected")).toBe("true");

    act(() => {
      tabs[1]?.click();
    });

    await expect
      .poll(() => container.querySelector('[role="grid"]')?.getAttribute("data-sheet"), {
        timeout: 15_000,
      })
      .toBe("1");
    expect(tabs[1]?.getAttribute("aria-selected")).toBe("true");
  }, 45_000);

  it("renders multi-slide PPTX with canvas pixels, speaker notes, and Next slide navigation", async () => {
    const src = toBlobUrl(
      await buildSamplePptx(),
      "application/vnd.openxmlformats-officedocument.presentationml.presentation",
    );
    const container = mountPreview({ src, name: "roadmap.pptx", kind: "pptx" });

    await expect
      .poll(() => {
        const canvas = container.querySelector<HTMLCanvasElement>("[data-office-pages] canvas");
        return canvas ? canvasHasNonUniformPixels(canvas) : false;
      }, { timeout: 30_000 })
      .toBe(true);

    expect(container.textContent).toContain("2 slides");
    expect(container.textContent).toContain("Slide 1 of 2");
    expect(container.querySelector('[role="note"]')?.textContent).toContain("Mention Q1 milestone");

    const nextButton = container.querySelector<HTMLButtonElement>('button[aria-label="Next slide"]');
    expect(nextButton).not.toBeNull();
    act(() => {
      nextButton?.click();
    });
    expect(container.textContent).toContain("Slide 2 of 2");
  }, 45_000);

  it("shows localized error for corrupt Office bytes and unlocks encrypted DOCX after wrong -> right password", async () => {
    const corruptSrc = toBlobUrl(encoder.encode("corrupt non-zip bytes"), "application/octet-stream");
    const corruptContainer = mountPreview({ src: corruptSrc, name: "broken.docx", kind: "docx" });
    await expect
      .poll(() => corruptContainer.querySelector('[role="alert"]')?.textContent ?? "", {
        timeout: 15_000,
      })
      .toContain("No preview for this file");
    cleanup?.();
    cleanup = null;

    const plainForEncrypt = await makeZipBytes(
      {
        "[Content_Types].xml":
          '<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>',
        "_rels/.rels":
          '<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>',
        "word/document.xml":
          `<?xml version="1.0" encoding="UTF-8"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>Quarterly Revenue Summary</w:t></w:r></w:p><w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body></w:document>`,
        "word/media/pad.bin": new Uint8Array(5000).map((_, i) => (i * 131 + 17) & 0xff),
      },
      "STORE",
    );
    const encrypted = buildAgileEncryptedPackage(plainForEncrypt, "open-sesame");
    const encSrc = toBlobUrl(encrypted, "application/octet-stream");
    const container = mountPreview({ src: encSrc, name: "secret.docx", kind: "docx" });

    await expect
      .poll(() => container.textContent ?? "", { timeout: 15_000 })
      .toContain("This file requires a password.");

    const submit = (value: string) => {
      const input = container.querySelector<HTMLInputElement>('input[name="password"]');
      const form = container.querySelector<HTMLFormElement>("form");
      if (!input || !form) throw new Error("password form missing");
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
      act(() => {
        setter?.call(input, value);
        input.dispatchEvent(new Event("input", { bubbles: true }));
        form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
      });
    };

    submit("wrong-password");
    await expect
      .poll(() => container.textContent ?? "", { timeout: 15_000 })
      .toContain("Incorrect password. Try again.");

    submit("open-sesame");
    await expect
      .poll(() => container.textContent ?? "", { timeout: 30_000 })
      .toContain("Quarterly Revenue Summary");
  }, 60_000);

  it("makes 0 TCP and 0 UDP loopback trap connections across adversarial DOCX, XLSX, and PPTX over HTTP and blob:", async () => {
    const trap = `http://127.0.0.1:${ports.tcpPort}`;
    const evilSvg =
      `<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40">` +
      `<style>@import url(${trap}/svg.css);</style>` +
      `<image href="${trap}/svg-img.png" width="40" height="40"/>` +
      `<script>fetch("${trap}/svg-script")</script>` +
      `</svg>`;

    const advDocx = await buildSampleDocx({
      "word/_rels/document.xml.rels":
        '<?xml version="1.0" encoding="UTF-8"?>' +
        '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">' +
        `<Relationship Id="rImg" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="${trap}/docx-img.png" TargetMode="External"/>` +
        `<Relationship Id="rTpl" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/attachedTemplate" Target="${trap}/docx.dotx" TargetMode="External"/>` +
        '<Relationship Id="rSvg" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/evil.svg"/>' +
        "</Relationships>",
      "word/media/evil.svg": evilSvg,
      "word/document.xml":
        '<?xml version="1.0" encoding="UTF-8"?>' +
        '<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture">' +
        "<w:body>" +
        `<w:p><w:r><w:instrText>INCLUDEPICTURE "${trap}/includepicture.png"</w:instrText></w:r></w:p>` +
        '<w:p><w:r><w:drawing><wp:inline><wp:extent cx="914400" cy="914400"/><wp:docPr id="1" name="EvilSvg"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="1" name="evil.svg"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rSvg"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="914400"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>' +
        '<w:p><w:r><w:rPr><w:b/><w:sz w:val="36"/></w:rPr><w:t>Safe Exfil Check</w:t></w:r></w:p>' +
        '<w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>' +
        "</w:body></w:document>",
    });

    const advXlsx = await buildSampleXlsx({
      "xl/_rels/workbook.xml.rels":
        '<?xml version="1.0" encoding="UTF-8"?>' +
        '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">' +
        '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>' +
        '<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet2.xml"/>' +
        `<Relationship Id="rExt" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/externalLinkPath" Target="${trap}/ext.xlsx" TargetMode="External"/>` +
        "</Relationships>",
    });

    const advPptx = await buildSamplePptx({
      "ppt/slides/slide1.xml":
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>' +
        '<p:sld xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main">' +
        '<p:cSld><p:bg><p:bgPr><a:solidFill><a:srgbClr val="F8FAFC"/></a:solidFill><a:effectLst/></p:bgPr></p:bg>' +
        '<p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>' +
        '<p:sp><p:nvSpPr><p:cNvPr id="2" name="Title"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr>' +
        '<p:spPr><a:xfrm><a:off x="685800" y="914400"/><a:ext cx="7772400" cy="1470025"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:solidFill><a:srgbClr val="1D4ED8"/></a:solidFill></p:spPr>' +
        '<p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:rPr lang="en-US" sz="3600" b="1"><a:solidFill><a:srgbClr val="FFFFFF"/></a:solidFill></a:rPr><a:t>Exfil Slide</a:t></a:r></a:p></p:txBody>' +
        "</p:sp>" +
        '<p:pic><p:nvPicPr><p:cNvPr id="3" name="EvilSvg"/><p:cNvPicPr/><p:nvPr/></p:nvPicPr><p:blipFill><a:blip r:embed="rSvg" r:link="rImg"/><a:stretch><a:fillRect/></a:stretch></p:blipFill><p:spPr><a:xfrm><a:off x="685800" y="2600000"/><a:ext cx="914400" cy="914400"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr></p:pic>' +
        "</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sld>",
      "ppt/slides/_rels/slide1.xml.rels":
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>' +
        '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">' +
        '<Relationship Id="rLayout1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideLayout" Target="../slideLayouts/slideLayout1.xml"/>' +
        `<Relationship Id="rVid" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/video" Target="${trap}/video.mp4" TargetMode="External"/>` +
        `<Relationship Id="rAud" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/audio" Target="${trap}/audio.mp3" TargetMode="External"/>` +
        `<Relationship Id="rImg" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="${trap}/slide-img.png" TargetMode="External"/>` +
        '<Relationship Id="rSvg" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="../media/evil.svg"/>' +
        "</Relationships>",
      "ppt/media/evil.svg": evilSvg,
    });

    const scenarios: readonly {
      readonly name: string;
      readonly kind: "docx" | "xlsx" | "pptx";
      readonly bytes: Uint8Array;
      readonly readySelector: string;
    }[] = [
      { name: "exfil-docx", kind: "docx", bytes: advDocx, readySelector: "[data-office-pages] canvas" },
      { name: "exfil-xlsx", kind: "xlsx", bytes: advXlsx, readySelector: '[role="grid"] canvas' },
      { name: "exfil-pptx", kind: "pptx", bytes: advPptx, readySelector: "[data-office-pages] canvas" },
    ];

    for (const scenario of scenarios) {
      const httpUrl = await commands.serveBinaryExfilFixture(
        scenario.name,
        scenario.kind,
        bytesToBase64(scenario.bytes),
        "application/octet-stream",
      );
      const blobUrl = toBlobUrl(scenario.bytes, "application/octet-stream");

      for (const src of [httpUrl, blobUrl]) {
        await commands.resetOfficeExfilTrap();
        const container = mountPreview({
          src,
          name: `${scenario.name}.${scenario.kind}`,
          kind: scenario.kind,
        });
        await expect
          .poll(() => {
            const canvas = container.querySelector<HTMLCanvasElement>(scenario.readySelector);
            return canvas ? canvasHasNonUniformPixels(canvas) : false;
          }, { timeout: 30_000 })
          .toBe(true);
        // discipline-allow: test-fixed-sleep proving absence: any async outbound exfil fetch would hit the loopback trap within 600ms.
        await new Promise((resolve) => setTimeout(resolve, 600));
        const reading = await commands.readOfficeExfilTrap();
        expect(reading, `${scenario.kind} (${src.startsWith("blob:") ? "blob" : "http"})`).toEqual({
          tcp: 0,
          udp: 0,
          lines: [],
        });
        cleanup?.();
        cleanup = null;
      }
    }
  }, 120_000);
});
