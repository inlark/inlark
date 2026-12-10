use base64::{engine::general_purpose::STANDARD, read::DecoderReader};
use std::{io, path::Path};

pub(super) fn suggested_name(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or("");
    let safe: String = last
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '<' | '>' | ':' | '"' | '|' | '?' | '*'))
        .take(150)
        .collect();
    let safe = safe[..safe.floor_char_boundary(240)].trim_matches([' ', '.']);
    let stem = safe
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "NUL" | "AUX" | "PRN")
        || ["COM", "LPT"].iter().any(|prefix| {
            stem.strip_prefix(prefix).is_some_and(|s| {
                matches!(
                    s,
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
        });
    if safe.is_empty() {
        "Attachment".into()
    } else if reserved {
        format!("_{safe}")
    } else {
        safe.into()
    }
}

pub(super) fn store(path: &Path, encoded: &str) -> Result<(), &'static str> {
    const MAX_BYTES: usize = 100_000_000;
    if encoded.len() > MAX_BYTES.div_ceil(3) * 4 {
        return Err("The attachment exceeds 100 MB.");
    }
    let dir = path.parent().ok_or("Choose a destination folder.")?;
    let mut file =
        tempfile::NamedTempFile::new_in(dir).map_err(|_| "Cannot write to that folder.")?;
    let mut bytes = DecoderReader::new(encoded.as_bytes(), &STANDARD);
    let count =
        io::copy(&mut bytes, &mut file).map_err(|_| "Could not read and save the attachment.")?;
    if count > MAX_BYTES as u64 {
        return Err("The attachment exceeds 100 MB.");
    }
    file.as_file()
        .sync_all()
        .map_err(|_| "Could not write the attachment.")?;
    file.persist(path)
        .map_err(|_| "Could not save the attachment at this location.")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn suggests_a_portable_basename() {
        assert_eq!(suggested_name(r"..\reports/../spring.pdf"), "spring.pdf");
        assert_eq!(suggested_name("a\u{202e}pdf.txt"), "apdf.txt");
        assert_eq!(suggested_name("con.txt"), "_con.txt");
        assert_eq!(suggested_name(".."), "Attachment");
    }

    #[test]
    fn decoding_errors_preserve_the_destination() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.txt");
        fs::write(&path, "original").unwrap();
        assert!(store(&path, &format!("{}!", "YWJj".repeat(4096))).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "original");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        store(&path, "c3ByaW5n").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "spring");
    }
}
