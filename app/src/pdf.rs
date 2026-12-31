//! Comments and marks in PDF files.

use std::path::Path;

use lopdf::{Dictionary, Document, Object};

#[derive(Debug, PartialEq)]
pub struct Mark {
    pub page: u32,
    pub kind: String,
    pub text: String,
}

/// Everything somebody added to a PDF. Marks without words are only counted.
pub fn marks(path: &Path) -> Result<(Vec<Mark>, usize), String> {
    let document = Document::load(path).map_err(|e| format!("The PDF could not be read: {e}"))?;
    let (mut marks, mut silent) = (Vec::new(), 0);
    for (number, id) in document.get_pages() {
        for note in document.get_page_annotations(id).unwrap_or_default() {
            let kind = note.get(b"Subtype").and_then(Object::as_name).map(|name| String::from_utf8_lossy(name).into_owned()).unwrap_or_default();
            if matches!(kind.as_str(), "Link" | "Widget" | "Popup") {
                continue;
            }
            let text = content(&document, note);
            if text.trim().is_empty() {
                silent += 1;
            } else {
                marks.push(Mark { page: number, kind, text: text.trim().replace('\r', "\n") });
            }
        }
    }
    Ok((marks, silent))
}

fn content(document: &Document, note: &Dictionary) -> String {
    let text = note.get(b"Contents").and_then(|text| document.dereference(text)).map(|(_, text)| text);
    text.ok().and_then(|text| lopdf::decode_text_string(text).ok()).unwrap_or_default()
}

/// As text for a note.
pub fn as_text((marks, silent): &(Vec<Mark>, usize)) -> String {
    let mut lines = Vec::new();
    let mut page = 0;
    for mark in marks {
        if mark.page != page {
            page = mark.page;
            lines.push(format!("## Page {page}"));
        }
        lines.push(format!("- {}", mark.text.replace('\n', "\n  ")));
    }
    if *silent > 0 {
        lines.push(format!("({silent} more marks have no comment.)"));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use lopdf::{dictionary, Stream};

    #[test]
    fn comments_are_found() {
        let mut pdf = Document::with_version("1.5");
        let pages = pdf.new_object_id();
        let note = pdf.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Highlight", "Contents" => Object::string_literal("Check this") });
        let empty = pdf.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Highlight" });
        let link = pdf.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Link", "Contents" => Object::string_literal("no") });
        let content = pdf.add_object(Stream::new(dictionary! {}, vec![]));
        let page = pdf.add_object(dictionary! { "Type" => "Page", "Parent" => pages, "Contents" => content, "Annots" => vec![note.into(), empty.into(), link.into()] });
        pdf.objects.insert(pages, dictionary! { "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1 }.into());
        let root = pdf.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
        pdf.trailer.set("Root", root);
        let path = std::env::temp_dir().join(format!("task-{}.pdf", uuid::Uuid::new_v4()));
        pdf.save(&path).unwrap();
        let found = marks(&path);
        let _ = std::fs::remove_file(&path);
        assert_eq!(as_text(&found.unwrap()), "## Page 1\n- Check this\n(1 more marks have no comment.)");
    }
}
