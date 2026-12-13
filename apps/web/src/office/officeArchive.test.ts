import JSZip from "jszip";
import { describe, expect, it } from "vitest";
import { prepareOffice } from "./officeArchive";
import { checkOfficeZipDirectory } from "./officeZipDirectory";
import { isPreviewError } from "./previewFailure";

const encoder = new TextEncoder();

async function makeZip(entries: Record<string, string | Uint8Array>): Promise<ArrayBuffer> {
  const zip = new JSZip();
  for (const [name, value] of Object.entries(entries)) {
    zip.file(name, value);
  }
  return await zip.generateAsync({ type: "arraybuffer", compression: "DEFLATE" });
}

function minimalDocx(overrides: Record<string, string | Uint8Array> = {}): Promise<ArrayBuffer> {
  return makeZip({
    "[Content_Types].xml":
      '<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>',
    "_rels/.rels":
      '<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>',
    "word/document.xml":
      '<?xml version="1.0" encoding="UTF-8"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>Hello Word</w:t></w:r></w:p></w:body></w:document>',
    ...overrides,
  });
}

function minimalPptx(overrides: Record<string, string | Uint8Array> = {}): Promise<ArrayBuffer> {
  return makeZip({
    "[Content_Types].xml":
      '<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/></Types>',
    "_rels/.rels":
      '<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="ppt/presentation.xml"/></Relationships>',
    "ppt/presentation.xml":
      '<?xml version="1.0" encoding="UTF-8"?><p:presentation xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"><p:sldIdLst/></p:presentation>',
    "ppt/slides/slide1.xml":
      '<?xml version="1.0" encoding="UTF-8"?><p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"><p:cSld/></p:sld>',
    ...overrides,
  });
}

function minimalXlsx(overrides: Record<string, string | Uint8Array> = {}): Promise<ArrayBuffer> {
  return makeZip({
    "[Content_Types].xml":
      '<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/></Types>',
    "_rels/.rels":
      '<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>',
    "xl/workbook.xml":
      '<?xml version="1.0" encoding="UTF-8"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Sheet1" sheetId="1" r:id="rId1"/></sheets></workbook>',
    "xl/_rels/workbook.xml.rels":
      '<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>',
    "xl/worksheets/sheet1.xml":
      '<?xml version="1.0" encoding="UTF-8"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>42</t></is></c></row></sheetData></worksheet>',
    ...overrides,
  });
}

describe("prepareOffice security hardening across DOCX, XLSX, PPTX", () => {
  it("strips external image/template relationships and embedded fonts in DOCX while keeping safe hyperlinks", async () => {
    const input = await minimalDocx({
      "word/_rels/document.xml.rels":
        '<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">' +
        '<Relationship Id="rSafe" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="https://example.com/docs" TargetMode="External"/>' +
        '<Relationship Id="rJs" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="javascript:alert(1)" TargetMode="External"/>' +
        '<Relationship Id="rImg" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="http://127.0.0.1:9999/leak.png" TargetMode="External"/>' +
        '<Relationship Id="rTpl" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/attachedTemplate" Target="http://127.0.0.1:9999/tpl.dotx" TargetMode="External"/>' +
        "</Relationships>",
      "word/fonts/embedded.odttf": new Uint8Array([1, 2, 3, 4]),
    });

    const prepared = await prepareOffice(input, "docx");
    const out = await JSZip.loadAsync(prepared.bytes);
    expect(out.file("word/fonts/embedded.odttf")).toBeNull();
    const rels = await out.file("word/_rels/document.xml.rels")?.async("string");
    expect(rels).toContain("https://example.com/docs");
    expect(rels).not.toContain("javascript:");
    expect(rels).not.toContain("leak.png");
    expect(rels).not.toContain("tpl.dotx");
  });

  it("rejects DOCTYPE declarations and deep XML nesting in PPTX slides and auxiliary XLSX XMLs", async () => {
    const pptxDoctype = await minimalPptx({
      "ppt/slides/slide1.xml":
        '<!DOCTYPE sld SYSTEM "http://127.0.0.1/xxe"><p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"/>',
    });
    await expect(prepareOffice(pptxDoctype, "pptx")).rejects.toMatchObject({
      code: "office-xml-declarations",
    });

    const deepOpen = Array.from({ length: 70 }, () => "<a>").join("");
    const deepClose = Array.from({ length: 70 }, () => "</a>").join("");
    const pptxDeep = await minimalPptx({
      "ppt/slides/slide1.xml": `<?xml version="1.0"?>${deepOpen}${deepClose}`,
    });
    await expect(prepareOffice(pptxDeep, "pptx")).rejects.toMatchObject({
      code: "office-xml-nesting",
    });

    const xlsxAuxDoctype = await minimalXlsx({
      "xl/drawings/drawing1.xml": '<!DOCTYPE d SYSTEM "http://127.0.0.1/xxe"><d/>',
    });
    await expect(prepareOffice(xlsxAuxDoctype, "xlsx")).rejects.toMatchObject({
      code: "office-xml-declarations",
    });
  });

  it("strips nested <Relationship> decoys and handles uppercase .RELS parts across DOCX, XLSX, and PPTX", async () => {
    const nestedRel =
      '<Relationship Id="rEvil" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="http://127.0.0.1:9999/exfil.png" TargetMode="External">' +
      '<Relationship Id="rDecoy" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="http://127.0.0.1:9999/decoy.png" TargetMode="External"/>' +
      "</Relationship>";
    const docxInput = await minimalDocx({
      "word/_rels/document.xml.RELS":
        `<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">${nestedRel}</Relationships>`,
    });
    const docxOut = await JSZip.loadAsync((await prepareOffice(docxInput, "docx")).bytes);
    const docxRels = await docxOut.file("word/_rels/document.xml.RELS")?.async("string");
    expect(docxRels).not.toContain("exfil.png");
    expect(docxRels).not.toContain("rEvil");

    const pptxInput = await minimalPptx({
      "ppt/slides/_rels/slide1.xml.RELS":
        `<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">${nestedRel}</Relationships>`,
    });
    const pptxOut = await JSZip.loadAsync((await prepareOffice(pptxInput, "pptx")).bytes);
    const pptxRels = await pptxOut.file("ppt/slides/_rels/slide1.xml.RELS")?.async("string");
    expect(pptxRels).not.toContain("exfil.png");
    expect(pptxRels).not.toContain("rEvil");

    const xlsxInput = await minimalXlsx({
      "xl/worksheets/_rels/sheet1.xml.RELS":
        `<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">${nestedRel}</Relationships>`,
    });
    const xlsxOut = await JSZip.loadAsync((await prepareOffice(xlsxInput, "xlsx")).bytes);
    const xlsxRels = await xlsxOut.file("xl/worksheets/_rels/sheet1.xml.RELS")?.async("string");
    expect(xlsxRels).not.toContain("exfil.png");
    expect(xlsxRels).not.toContain("rEvil");
  });

  it("strips external media relationships and embedded fonts in PPTX while preserving relative internal targets", async () => {
    const input = await minimalPptx({
      "ppt/slideLayouts/slideLayout1.xml":
        '<?xml version="1.0" encoding="UTF-8"?><p:sldLayout xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"/>',
      "ppt/slides/_rels/slide1.xml.rels":
        '<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">' +
        '<Relationship Id="rLayout" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideLayout" Target="../slideLayouts/slideLayout1.xml"/>' +
        '<Relationship Id="rAudio" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/audio" Target="http://127.0.0.1:9999/audio.mp3" TargetMode="External"/>' +
        '<Relationship Id="rVideo" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/video" Target="http://127.0.0.1:9999/video.mp4" TargetMode="External"/>' +
        "</Relationships>",
      "ppt/fonts/font1.fntdata": new Uint8Array([9, 8, 7]),
    });

    const prepared = await prepareOffice(input, "pptx");
    const out = await JSZip.loadAsync(prepared.bytes);
    expect(out.file("ppt/fonts/font1.fntdata")).toBeNull();
    const rels = await out.file("ppt/slides/_rels/slide1.xml.rels")?.async("string");
    expect(rels).toContain("../slideLayouts/slideLayout1.xml");
    expect(rels).not.toContain("audio.mp3");
    expect(rels).not.toContain("video.mp4");
  });

  it("strips externalLink relationships in XLSX while keeping worksheet targets intact", async () => {
    const input = await minimalXlsx({
      "xl/_rels/workbook.xml.rels":
        '<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">' +
        '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>' +
        '<Relationship Id="rExt" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/externalLinkPath" Target="http://127.0.0.1:9999/other.xlsx" TargetMode="External"/>' +
        "</Relationships>",
    });

    const prepared = await prepareOffice(input, "xlsx");
    expect(prepared.view).toBeDefined();
    const out = await JSZip.loadAsync(prepared.bytes);
    const rels = await out.file("xl/_rels/workbook.xml.rels")?.async("string");
    expect(rels).toContain("worksheets/sheet1.xml");
    expect(rels).not.toContain("other.xlsx");
  });

  it("rejects traversal ZIP entry names in all formats", async () => {
    const evil = await minimalPptx({ "../escape.xml": "<x/>" });
    try {
      await prepareOffice(evil, "pptx");
      expect.unreachable("should have rejected traversal path");
    } catch (error) {
      expect(isPreviewError(error)).toBe(true);
    }
  });

  it("rejects non-ZIP input with PreviewError", () => {
    const garbage = encoder.encode("not a zip archive at all");
    const buf = garbage.buffer.slice(
      garbage.byteOffset,
      garbage.byteOffset + garbage.byteLength,
    );
    try {
      checkOfficeZipDirectory(buf, "docx");
      expect.unreachable("should have rejected non-zip");
    } catch (error) {
      expect(isPreviewError(error)).toBe(true);
    }
  });
});
