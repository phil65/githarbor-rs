//! Paths in the headers of Git's diffs.

/// A path as Git writes it in the headers of a diff, without its quotes and escapes.
pub(crate) fn unquoted(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
        let inner = &trimmed[1..trimmed.len() - 1];
        let mut raw_bytes = Vec::with_capacity(inner.len());
        let bytes = inner.as_bytes();
        let mut idx = 0;
        while idx < bytes.len() {
            if bytes[idx] == b'\\' && idx + 1 < bytes.len() {
                match bytes[idx + 1] {
                    b'"' => {
                        raw_bytes.push(b'"');
                        idx += 2;
                    }
                    b'\\' => {
                        raw_bytes.push(b'\\');
                        idx += 2;
                    }
                    b't' => {
                        raw_bytes.push(b'\t');
                        idx += 2;
                    }
                    b'n' => {
                        raw_bytes.push(b'\n');
                        idx += 2;
                    }
                    b'r' => {
                        raw_bytes.push(b'\r');
                        idx += 2;
                    }
                    b'0'..=b'3'
                        if idx + 3 < bytes.len()
                            && matches!(bytes[idx + 2], b'0'..=b'7')
                            && matches!(bytes[idx + 3], b'0'..=b'7') =>
                    {
                        let val = ((bytes[idx + 1] - b'0') << 6)
                            | ((bytes[idx + 2] - b'0') << 3)
                            | (bytes[idx + 3] - b'0');
                        raw_bytes.push(val);
                        idx += 4;
                    }
                    other => {
                        raw_bytes.push(b'\\');
                        raw_bytes.push(other);
                        idx += 2;
                    }
                }
            } else {
                raw_bytes.push(bytes[idx]);
                idx += 1;
            }
        }
        return String::from_utf8_lossy(&raw_bytes).into_owned();
    }
    trimmed.to_string()
}

/// The path of a `---` or `+++` line without `a/` or `b/`.
pub(crate) fn header_path(raw: &str) -> String {
    let before_tab = raw.split('\t').next().unwrap_or(raw).trim();
    if before_tab == "/dev/null" {
        return "/dev/null".to_string();
    }
    let unquoted = unquoted(before_tab);
    unquoted
        .strip_prefix("a/")
        .or_else(|| unquoted.strip_prefix("b/"))
        .unwrap_or(&unquoted)
        .to_string()
}

fn take_quoted_token(s: &str) -> Option<(&str, &str)> {
    let bytes = s.as_bytes();
    if bytes.first() != Some(&b'"') {
        return None;
    }
    let mut i = 1;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            i += 2;
            continue;
        }
        if bytes[i] == b'"' {
            return Some((&s[..=i], s[i + 1..].trim_start()));
        }
        i += 1;
    }
    None
}

/// The old and the new path of a `diff --git` line, `rest` being what follows that.
pub(crate) fn header_paths(rest: &str) -> (String, String) {
    let rest = rest.trim();
    if let Some((first, rem)) = take_quoted_token(rest) {
        let second = take_quoted_token(rem).map_or(rem, |(tok, _)| tok);
        return (header_path(first), header_path(second));
    }
    if rest.ends_with('"')
        && let Some(pos) = rest.find(" \"")
    {
        return (header_path(&rest[..pos]), header_path(&rest[pos + 1..]));
    }
    // Common case where old and new paths are identical: `a/<p> b/<p>`.
    if rest.starts_with("a/") && rest.len() >= 5 && (rest.len() - 5).is_multiple_of(2) {
        let p_len = (rest.len() - 5) / 2;
        if rest.is_char_boundary(2 + p_len)
            && rest.is_char_boundary(5 + p_len)
            && &rest[2 + p_len..5 + p_len] == " b/"
            && rest[2..2 + p_len] == rest[5 + p_len..]
        {
            let p = rest[2..2 + p_len].to_string();
            return (p.clone(), p);
        }
    }
    if let Some((left, right)) = rest.strip_prefix("a/").and_then(|s| s.split_once(" b/")) {
        return (left.to_string(), right.to_string());
    }
    let mut parts = rest.split_whitespace();
    let old = parts.next().map(header_path).unwrap_or_default();
    let new = parts.next().map(header_path).unwrap_or_default();
    (old, new)
}
