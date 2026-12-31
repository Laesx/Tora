//! Words for an anime's fields (port of `src/lib/anime.ts`).

/// `LIGHT_NOVEL` → "Light Novel", with a few labels of their own.
pub fn enum_label(value: &str) -> String {
    match value {
        "" => "—".into(),
        "RELEASING" => "Airing".into(),
        "NOT_YET_RELEASED" => "Not yet aired".into(),
        "HIATUS" => "On hiatus".into(),
        "TV_SHORT" => "TV Short".into(),
        "ONA" | "OVA" | "TV" => value.into(),
        _ => value
            .split('_')
            .map(|word| {
                let mut chars = word.chars();
                let first = chars.next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
                first + &chars.as_str().to_lowercase()
            })
            .collect::<Vec<_>>()
            .join(" "),
    }
}

/// A synopsis without its HTML: tags dropped, the common entities decoded, at most one empty line.
pub fn plain_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        let tag = &rest[start..];
        // A lone "<" is text
        let Some(end) = tag.find('>').filter(|_| tag[1..].starts_with(|c: char| c.is_ascii_alphabetic() || c == '/'))
        else {
            out.push('<');
            rest = &tag[1..];
            continue;
        };
        let name = tag[1..end].trim_start_matches('/').to_ascii_lowercase();
        if name.starts_with("br") || name == "p" {
            out.push('\n');
        }
        rest = &tag[end + 1..];
    }
    out.push_str(rest);
    for (entity, text) in
        [("&quot;", "\""), ("&#039;", "'"), ("&#39;", "'"), ("&lt;", "<"), ("&gt;", ">"), ("&mdash;", "—"), ("&nbsp;", " "), ("&amp;", "&")]
    {
        out = out.replace(entity, text);
    }
    let mut lines: Vec<&str> = Vec::new();
    for line in out.lines().map(str::trim) {
        if !line.is_empty() || lines.last().is_some_and(|l| !l.is_empty()) {
            lines.push(line);
        }
    }
    lines.join("\n").trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enums_in_words() {
        let words = ["LIGHT_NOVEL", "TV", "TV_SHORT", "MOVIE", "RELEASING", ""].map(enum_label);
        assert_eq!(words, ["Light Novel", "TV", "TV Short", "Movie", "Airing", "—"]);
    }

    #[test]
    fn synopses_lose_their_tags() {
        assert_eq!(plain_text("One<br><br>\n\n<i>Two</i> &amp; three"), "One\n\nTwo & three");
        assert_eq!(plain_text("a < b &quot;c&quot; <3"), "a < b \"c\" <3");
        assert_eq!(plain_text("&amp;lt;"), "&lt;");
        assert_eq!(plain_text(""), "");
    }
}
