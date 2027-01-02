//! The SHA-256 that a `SHA256SUMS` file names for one release file.

use std::path::Path;

/// The digest of the file name of `archive`, in lower case. A file that is listed twice has none.
pub fn expected_checksum_from_sums(archive: &Path, sums: &str) -> Result<String, String> {
    let name = archive
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or("archive name is not UTF-8")?;
    let matches: Vec<_> = sums
        .lines()
        .filter_map(|line| {
            let (hash, name_in_sums) = line.split_once(char::is_whitespace)?;
            (name_in_sums.trim().trim_start_matches('*') == name).then_some(hash)
        })
        .collect();
    if matches.len() != 1 {
        return Err("missing or duplicate checksum".into());
    }
    validate_sha256_hex(matches[0])
}

pub fn validate_sha256_hex(hash: &str) -> Result<String, String> {
    if !crate::primitives::is_sha256_hex(hash) {
        return Err("invalid SHA256".into());
    }
    Ok(hash.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_valid_line_of_the_exact_file_gives_its_digest() {
        let (upper, other) = ("AB".repeat(32), "cd".repeat(32));
        let of = |sums: &str| expected_checksum_from_sums(Path::new("dist/app.zip"), sums);
        let listed = format!("{other}  my-app.zip\r\n{upper} *app.zip\r\n");
        assert_eq!(of(&listed), Ok(upper.to_ascii_lowercase()));
        let twice = format!("{upper}  app.zip\n{other}  app.zip\n");
        for refused in ["", "abc  app.zip", "app.zip", &twice] {
            assert!(of(refused).is_err(), "{refused}");
        }
    }
}
