//! A fixed set of common HTML named character references. CommonMark recognizes every HTML5 name; a
//! name outside this set stays literal text (`&unknown;`).

const ENTITIES: &[(&str, &str)] = &[
    ("AElig", "Æ"),
    ("Aacute", "Á"),
    ("Agrave", "À"),
    ("Alpha", "Α"),
    ("Auml", "Ä"),
    ("Beta", "Β"),
    ("Ccedil", "Ç"),
    ("Dagger", "‡"),
    ("Delta", "Δ"),
    ("Eacute", "É"),
    ("Gamma", "Γ"),
    ("Lambda", "Λ"),
    ("Ntilde", "Ñ"),
    ("Omega", "Ω"),
    ("Ouml", "Ö"),
    ("Phi", "Φ"),
    ("Pi", "Π"),
    ("Prime", "″"),
    ("Psi", "Ψ"),
    ("Sigma", "Σ"),
    ("Theta", "Θ"),
    ("Uuml", "Ü"),
    ("aacute", "á"),
    ("acute", "´"),
    ("aelig", "æ"),
    ("agrave", "à"),
    ("alpha", "α"),
    ("amp", "&"),
    ("and", "∧"),
    ("ang", "∠"),
    ("apos", "'"),
    ("approx", "≈"),
    ("aring", "å"),
    ("asymp", "≈"),
    ("atilde", "ã"),
    ("auml", "ä"),
    ("bdquo", "„"),
    ("beta", "β"),
    ("brvbar", "¦"),
    ("bull", "•"),
    ("cap", "∩"),
    ("ccedil", "ç"),
    ("cedil", "¸"),
    ("cent", "¢"),
    ("check", "✓"),
    ("chi", "χ"),
    ("circ", "ˆ"),
    ("clubs", "♣"),
    ("colon", ":"),
    ("comma", ","),
    ("copy", "©"),
    ("cross", "✗"),
    ("cup", "∪"),
    ("curren", "¤"),
    ("dArr", "⇓"),
    ("dagger", "†"),
    ("darr", "↓"),
    ("deg", "°"),
    ("delta", "δ"),
    ("diams", "♦"),
    ("divide", "÷"),
    ("dollar", "$"),
    ("eacute", "é"),
    ("ecirc", "ê"),
    ("egrave", "è"),
    ("empty", "∅"),
    ("emsp", "\u{2003}"),
    ("ensp", "\u{2002}"),
    ("epsilon", "ε"),
    ("equiv", "≡"),
    ("eta", "η"),
    ("euml", "ë"),
    ("euro", "€"),
    ("exist", "∃"),
    ("forall", "∀"),
    ("frac12", "½"),
    ("frac14", "¼"),
    ("frac34", "¾"),
    ("gamma", "γ"),
    ("ge", "≥"),
    ("gt", ">"),
    ("hArr", "⇔"),
    ("harr", "↔"),
    ("hearts", "♥"),
    ("hellip", "…"),
    ("iacute", "í"),
    ("icirc", "î"),
    ("iexcl", "¡"),
    ("igrave", "ì"),
    ("infin", "∞"),
    ("int", "∫"),
    ("iota", "ι"),
    ("iquest", "¿"),
    ("isin", "∈"),
    ("iuml", "ï"),
    ("kappa", "κ"),
    ("lArr", "⇐"),
    ("lambda", "λ"),
    ("lang", "⟨"),
    ("laquo", "«"),
    ("larr", "←"),
    ("lceil", "⌈"),
    ("ldquo", "\u{201C}"),
    ("le", "≤"),
    ("lfloor", "⌊"),
    ("lowast", "∗"),
    ("loz", "◊"),
    ("lrm", "\u{200E}"),
    ("lsaquo", "‹"),
    ("lsquo", "\u{2018}"),
    ("lt", "<"),
    ("macr", "¯"),
    ("mdash", "—"),
    ("micro", "µ"),
    ("middot", "·"),
    ("minus", "−"),
    ("mu", "μ"),
    ("nabla", "∇"),
    ("nbsp", "\u{A0}"),
    ("ndash", "–"),
    ("ne", "≠"),
    ("ni", "∋"),
    ("not", "¬"),
    ("notin", "∉"),
    ("nsub", "⊄"),
    ("ntilde", "ñ"),
    ("nu", "ν"),
    ("oacute", "ó"),
    ("ocirc", "ô"),
    ("ograve", "ò"),
    ("omega", "ω"),
    ("oplus", "⊕"),
    ("or", "∨"),
    ("ordf", "ª"),
    ("ordm", "º"),
    ("oslash", "ø"),
    ("otimes", "⊗"),
    ("ouml", "ö"),
    ("para", "¶"),
    ("part", "∂"),
    ("percnt", "%"),
    ("period", "."),
    ("permil", "‰"),
    ("perp", "⊥"),
    ("phi", "φ"),
    ("pi", "π"),
    ("plusmn", "±"),
    ("pound", "£"),
    ("prime", "′"),
    ("prod", "∏"),
    ("prop", "∝"),
    ("psi", "ψ"),
    ("quot", "\""),
    ("rArr", "⇒"),
    ("radic", "√"),
    ("rang", "⟩"),
    ("raquo", "»"),
    ("rarr", "→"),
    ("rceil", "⌉"),
    ("rdquo", "\u{201D}"),
    ("reg", "®"),
    ("rfloor", "⌋"),
    ("rho", "ρ"),
    ("rlm", "\u{200F}"),
    ("rsaquo", "›"),
    ("rsquo", "\u{2019}"),
    ("sbquo", "‚"),
    ("sdot", "⋅"),
    ("sect", "`"),
    ("shy", "\u{AD}"),
    ("sigma", "σ"),
    ("sim", "∼"),
    ("spades", "♠"),
    ("star", "☆"),
    ("sub", "⊂"),
    ("sube", "⊆"),
    ("sum", "∑"),
    ("sup", "⊃"),
    ("sup1", "¹"),
    ("sup2", "²"),
    ("sup3", "³"),
    ("supe", "⊇"),
    ("szlig", "ß"),
    ("tau", "τ"),
    ("there4", "∴"),
    ("theta", "θ"),
    ("thinsp", "\u{2009}"),
    ("times", "×"),
    ("trade", "™"),
    ("uArr", "⇑"),
    ("uacute", "ú"),
    ("uarr", "↑"),
    ("ucirc", "û"),
    ("ugrave", "ù"),
    ("uml", "¨"),
    ("upsilon", "υ"),
    ("uuml", "ü"),
    ("xi", "ξ"),
    ("yacute", "ý"),
    ("yen", "¥"),
    ("yuml", "ÿ"),
    ("zeta", "ζ"),
    ("zwj", "\u{200D}"),
    ("zwnj", "\u{200C}"),
];

/// Every HTML5 named character reference, one `name value` line each, sorted by name (from the
/// character-entities 2.0.2 package, MIT, which the web client decodes with). `NewLine` and `Tab` are escaped.
const HTML_ENTITIES: &str = include_str!("entity_names.txt");

/// The value of an HTML5 named character reference (`name` without `&` and `;`).
pub(crate) fn html_entity(name: &str) -> Option<&'static str> {
    let b = HTML_ENTITIES.as_bytes();
    let (mut low, mut high) = (0, b.len());
    while low < high {
        // The line around the middle: neither a name nor a value contains a line feed.
        let middle = low + (high - low) / 2;
        let start = b[low..middle]
            .iter()
            .rposition(|&c| c == b'\n')
            .map_or(low, |at| low + at + 1);
        let end = middle + b[middle..high].iter().position(|&c| c == b'\n')?;
        let (key, value) = HTML_ENTITIES[start..end].split_once(' ')?;
        match key.cmp(name) {
            std::cmp::Ordering::Less => low = end + 1,
            std::cmp::Ordering::Greater => high = start,
            std::cmp::Ordering::Equal => {
                return Some(match value {
                    "\\n" => "\n",
                    "\\t" => "\t",
                    _ => value,
                });
            }
        }
    }
    None
}

/// The text a named character reference stands for.
pub(crate) fn lookup_entity(name: &str) -> Option<&'static str> {
    ENTITIES
        .binary_search_by(|(n, _)| n.cmp(&name))
        .ok()
        .map(|i| ENTITIES[i].1)
}

/// Decodes a leading HTML named or numeric character reference (`&amp;`, `&#38;`, `&#x26;`),
/// returning `(decoded_text, consumed_source_bytes)` using the exact rules of the inline parser.
pub fn decode_html_entity(input: &str) -> Option<(String, usize)> {
    let b = input.as_bytes();
    if b.first() != Some(&b'&') {
        return None;
    }
    let mut i = 1;
    if b.get(i) == Some(&b'#') {
        i += 1;
        let hex = matches!(b.get(i), Some(b'x' | b'X'));
        if hex {
            i += 1;
        }
        let start = i;
        let max = if hex { 6 } else { 7 };
        while i < b.len()
            && i - start < max
            && (if hex {
                b[i].is_ascii_hexdigit()
            } else {
                b[i].is_ascii_digit()
            })
        {
            i += 1;
        }
        if i == start || b.get(i) != Some(&b';') {
            return None;
        }
        let digits = std::str::from_utf8(&b[start..i]).ok()?;
        let code = u32::from_str_radix(digits, if hex { 16 } else { 10 }).ok()?;
        let c = if code == 0 {
            '\u{FFFD}'
        } else {
            char::from_u32(code).unwrap_or('\u{FFFD}')
        };
        return Some((c.to_string(), i + 1));
    }
    let start = i;
    while i < b.len() && i - start < 32 && b[i].is_ascii_alphanumeric() {
        i += 1;
    }
    if i == start || b.get(i) != Some(&b';') || !b[start].is_ascii_alphabetic() {
        return None;
    }
    let name = std::str::from_utf8(&b[start..i]).ok()?;
    lookup_entity(name).map(|v| (v.to_string(), i + 1))
}

#[cfg(test)]
mod tests {
    use super::{HTML_ENTITIES, html_entity};

    #[test]
    fn every_html_entity_is_found() {
        let mut count = 0;
        for line in HTML_ENTITIES.lines() {
            let (name, value) = line.split_once(' ').unwrap();
            let found = html_entity(name).unwrap_or_else(|| panic!("{name}"));
            assert!(
                found == value || matches!(name, "NewLine" | "Tab"),
                "{name}"
            );
            count += 1;
        }
        assert_eq!(count, 2125);
        assert_eq!(html_entity("NewLine"), Some("\n"));
        for unknown in ["", "A", "zzz", "copyright", "amp;"] {
            assert_eq!(html_entity(unknown), None, "{unknown}");
        }
    }

    #[test]
    fn table_is_sorted_for_binary_search() {
        assert!(super::ENTITIES.windows(2).all(|w| w[0].0 < w[1].0));
        assert_eq!(super::lookup_entity("amp"), Some("&"));
        assert_eq!(super::lookup_entity("nope"), None);
        assert_eq!(
            super::decode_html_entity("&amp;rest"),
            Some(("&".into(), 5))
        );
        assert_eq!(
            super::decode_html_entity("&copy;&amp;"),
            Some(("©".into(), 6))
        );
        assert_eq!(super::decode_html_entity("&#38;x"), Some(("&".into(), 5)));
        assert_eq!(super::decode_html_entity("&#x26;x"), Some(("&".into(), 6)));
        assert_eq!(
            super::decode_html_entity("&#0;x"),
            Some(("\u{FFFD}".into(), 4))
        );
        assert_eq!(super::decode_html_entity("&nope;x"), None);
    }
}
