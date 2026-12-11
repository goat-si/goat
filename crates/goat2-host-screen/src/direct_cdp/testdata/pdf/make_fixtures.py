#!/usr/bin/env python3
"""Builds the PDF text-extraction fixtures shared by apps/desktop (PdfText.ts) and goat2-host-screen (pdf_text.rs).

chrome-report.pdf is a page printed by headless Chrome (Skia: Type0/Identity-H fonts with ToUnicode maps, one-glyph
Type3 fonts for Hangul), sanitized here: embedded font programs and Type3 glyph drawings are emptied (text
extraction never reads them) and the cross-reference table is rebuilt. The others are built from scratch.

Usage: make_fixtures.py <chrome-printed.pdf> <out-dir>
"""
import re
import sys
import zlib
from pathlib import Path


def write_pdf(path, objects, trailer_extra=b"", version=b"1.4"):
    """objects: list of (number, bytes body without 'obj'/'endobj'). Root is object 1 unless trailer says else."""
    out = bytearray(b"%PDF-" + version + b"\n%\xe2\xe3\xcf\xd3\n")
    offsets = {}
    for num, body in objects:
        offsets[num] = len(out)
        out += b"%d 0 obj\n" % num + body + b"\nendobj\n"
    size = max(offsets) + 1
    xref = len(out)
    out += b"xref\n0 %d\n0000000000 65535 f \n" % size
    for n in range(1, size):
        out += (b"%010d 00000 n \n" % offsets[n]) if n in offsets else b"0000000000 65535 f \n"
    out += b"trailer\n<< /Size %d " % size + trailer_extra + b">>\nstartxref\n%d\n%%%%EOF\n" % xref
    Path(path).write_bytes(bytes(out))


def stream(dict_body, data, compress=True):
    if compress:
        data = zlib.compress(data)
        dict_body += b" /Filter /FlateDecode"
    return b"<< " + dict_body + b" /Length %d >>\nstream\n" % len(data) + data + b"\nendstream"


def sanitize_chrome(src, dst):
    raw = Path(src).read_bytes()
    objs = []
    charprocs = set()
    for m in re.finditer(rb"/CharProcs\s*<<(.*?)>>", raw, re.S):
        charprocs.update(int(n) for n in re.findall(rb"(\d+) 0 R", m.group(1)))
    for m in re.finditer(rb"(\d+) 0 obj\s*(.*?)\s*endobj", raw, re.S):
        num, body = int(m.group(1)), m.group(2)
        is_font_program = re.match(rb"<<[^>]*/Length1", body) is not None
        if b"stream" in body and (is_font_program or num in charprocs):
            body = stream(b"", b"", compress=False)
        objs.append((num, body))
    root = re.search(rb"/Root (\d+ 0 R)", raw).group(1)
    write_pdf(dst, objs, b"/Root " + root + b" ")


def structured(dst):
    # Page content: kerning in TJ, a word gap, a new line, an inline image whose bytes look like operators, a form.
    content = (
        b"BT /F1 12 Tf 72 720 Td (Invoice) Tj ( #2041) Tj ET\n"
        b"BT /F1 10 Tf 72 700 Td [(Am)-20(ount) -600 (due:)] TJ ( 1,250.00 EUR) Tj 0 -14 Td (\x01nal notice \x80 paid) Tj ET\n"
        b"q 10 0 0 10 72 600 cm BI /W 4 /H 1 /BPC 8 /CS /G ID \x00ET) Tj (bad) Tj BT\xff EI Q\n"
        b"q /Fm1 Do Q\n"
    )
    form = b"BT /F1 9 Tf 72 560 Td (Signed by the treasurer) Tj ET"
    font = (b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding << /Type /Encoding /BaseEncoding "
            b"/WinAnsiEncoding /Differences [1 /fi 128 /uni2192] >> >>")
    # Objects 1-4 live in an object stream (PDF 1.5); 5 (content) and 6 (form) are top-level streams.
    inner = [
        (1, b"<< /Type /Catalog /Pages 2 0 R >>"),
        (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 /Resources << /Font << /F1 4 0 R >> /XObject << /Fm1 6 0 R >> >> >>"),
        (3, b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents [5 0 R 8 0 R] >>"),
        (4, font),
    ]
    header = b" ".join(b"%d %d" % (n, 0) for n, _ in inner)
    bodies = b""
    offs = []
    for _, body in inner:
        offs.append(len(bodies))
        bodies += body + b"\n"
    header = b" ".join(b"%d %d" % (n, o) for (n, _), o in zip(inner, offs)) + b"\n"
    objstm = stream(b"/Type /ObjStm /N %d /First %d" % (len(inner), len(header)), header + bodies)
    objects = [
        (5, stream(b"", content)),
        (6, stream(b"/Type /XObject /Subtype /Form /BBox [0 0 612 792]", form)),
        (7, objstm),
        (8, stream(b"", b"BT /F1 10 Tf 72 540 Td <54686520656E64> Tj ET")),
    ]
    write_pdf(dst, objects, b"/Root 1 0 R ", version=b"1.5")


def encrypted(dst):
    objects = [
        (1, b"<< /Type /Catalog /Pages 2 0 R >>"),
        (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        (3, b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R >>"),
        (4, stream(b"", b"\x9a\x13\xf0\x88 scrambled \x01\x02")),
        (5, b"<< /Filter /Standard /V 2 /R 3 /Length 128 /P -1028 /O <00> /U <00> >>"),
    ]
    write_pdf(dst, objects, b"/Root 1 0 R /Encrypt 5 0 R /ID [<01> <01>] ")


def scanned(dst):
    image = stream(b"/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray /BitsPerComponent 8",
                   b"\x00\xff\xff\x00")
    objects = [
        (1, b"<< /Type /Catalog /Pages 2 0 R >>"),
        (2, b"<< /Type /Pages /Kids [3 0 R 6 0 R] /Count 2 >>"),
        (3, b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /XObject << /Im1 5 0 R >> >> /Contents 4 0 R >>"),
        (4, stream(b"", b"q 612 0 0 792 0 0 cm /Im1 Do Q")),
        (5, image),
        (6, b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /XObject << /Im1 5 0 R >> >> /Contents 4 0 R >>"),
    ]
    write_pdf(dst, objects, b"/Root 1 0 R ")


if __name__ == "__main__":
    chrome, out = sys.argv[1], Path(sys.argv[2])
    out.mkdir(parents=True, exist_ok=True)
    sanitize_chrome(chrome, out / "chrome-report.pdf")
    structured(out / "structured.pdf")
    encrypted(out / "encrypted.pdf")
    scanned(out / "scanned.pdf")

