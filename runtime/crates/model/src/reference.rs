//! The reference pages for people who configure a solution
//! (`docs/reference/`): key tables, one per section, written as Markdown.
//! The crate that defines the keys holds the tables, so that its checks and
//! its page read the same names.

use std::fmt::Write as _;

/// One key: its name, its type, its default (`—` for none), what it does
/// and, where given, an example.
pub struct Key {
    pub name: &'static str,
    pub kind: &'static str,
    pub default: &'static str,
    pub about: &'static str,
    pub example: &'static str,
}

/// A key as one table row.
pub const fn key(
    name: &'static str,
    kind: &'static str,
    default: &'static str,
    about: &'static str,
) -> Key {
    Key {
        name,
        kind,
        default,
        about,
        example: "",
    }
}

impl Key {
    /// The key with an example of how it is written.
    #[must_use]
    pub const fn eg(self, example: &'static str) -> Self {
        Self { example, ..self }
    }
}

/// A section: where it is written, what it is for, an example, its keys.
pub struct Section {
    pub path: &'static str,
    pub about: &'static str,
    pub example: &'static str,
    pub keys: &'static [Key],
}

impl Section {
    /// The names of its keys (what a check allows).
    pub fn names(&self) -> Vec<&'static str> {
        self.keys.iter().map(|k| k.name).collect()
    }
}

/// A page: title, introduction, where its tables are and how it is
/// regenerated, its sections.
pub fn page(
    title: &str,
    intro: &str,
    (source, regenerate): (&str, &str),
    sections: &[&Section],
) -> String {
    let mut out = format!(
        "# {title}\n\n{intro}\n\nGenerated from the key tables of `{source}` — the same tables the checks read. \
         Do not edit; regenerate with `{regenerate}`.\n"
    );
    for s in sections {
        section(&mut out, s);
    }
    out
}

/// One section as Markdown: heading, about, example, key table (with an
/// example column when a key has one).
pub fn section(out: &mut String, section: &Section) {
    let _ = write!(out, "\n## `{}`\n\n{}\n", section.path, section.about);
    if !section.example.is_empty() {
        let _ = write!(out, "\n```yaml\n{}\n```\n", section.example.trim_end());
    }
    let examples = section.keys.iter().any(|k| !k.example.is_empty());
    out.push_str(if examples {
        "\n| Key | Type | Default | What it does | Example |\n|---|---|---|---|---|\n"
    } else {
        "\n| Key | Type | Default | What it does |\n|---|---|---|---|\n"
    });
    for k in section.keys {
        let _ = write!(
            out,
            "| `{}` | {} | {} | {} |",
            k.name, k.kind, k.default, k.about
        );
        if examples {
            let eg = if k.example.is_empty() {
                "—".to_owned()
            } else {
                format!("`{}`", k.example)
            };
            let _ = write!(out, " {eg} |");
        }
        out.push('\n');
    }
}
