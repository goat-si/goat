//! Builds small Office files for the tests here and in tests/document_worker.rs.

use std::io::Write;

/// A zip file with these parts.
pub fn package(parts: &[(&str, &str)]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, body) in parts {
        zip.start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(body.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

pub fn docx(body: &str) -> Vec<u8> {
    package(&[(
        "word/document.xml",
        &format!(
            "<w:document><w:body><w:p><w:r><w:t>{body}</w:t></w:r></w:p></w:body></w:document>"
        ),
    )])
}

pub fn xlsx(cell: &str) -> Vec<u8> {
    package(&[
        (
            "xl/workbook.xml",
            "<workbook><sheets><sheet name=\"Budget\"/></sheets></workbook>",
        ),
        (
            "xl/sharedStrings.xml",
            &format!("<sst><si><t>unused</t></si><si><t>{cell}</t></si></sst>"),
        ),
        (
            "xl/worksheets/sheet1.xml",
            "<worksheet><sheetData><row><c t=\"s\"><v>1</v></c><c><f>A1*2</f><v>42</v></c>\
             <c t=\"inlineStr\"><is><t>inline</t></is></c></row></sheetData></worksheet>",
        ),
    ])
}

pub fn pptx(slides: &[&str]) -> Vec<u8> {
    let parts: Vec<(String, String)> = slides
        .iter()
        .enumerate()
        .map(|(n, text)| {
            (
                format!("ppt/slides/slide{}.xml", n + 1),
                format!("<p:sld><a:p><a:r><a:t>{text}</a:t></a:r></a:p></p:sld>"),
            )
        })
        .collect();
    let parts: Vec<(&str, &str)> = parts.iter().map(|(n, b)| (&**n, &**b)).collect();
    package(&parts)
}
