//! Load and validation errors. All problems of a bundle are reported at once.
//! Codes are stable: tools and the workbench may match on them.

use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Code {
    Io,
    Yaml,
    ApiVersion,
    Name,
    Spec,
    Duplicate,
    MissingRef,
    MissingFile,
    /// A pointer file that is invalid or whose content is not available.
    Artifact,
    /// Strict YAML gate (`crate::gate`).
    YamlDirective,
    YamlAnchor,
    YamlAlias,
    YamlTag,
    YamlMergeKey,
    YamlDuplicateKey,
    /// A mapping key that is not a scalar.
    YamlKey,
    /// A file beyond a size, depth, node or scalar limit.
    YamlLimit,
    /// A step that is not one block call (`crate::steps`).
    Step,
    UnknownBlock,
    /// A reference to a value no step produces.
    UnknownValue,
    /// A reference to a value a later step produces.
    LateValue,
    UnknownField,
    MissingInput,
    MissingParam,
    TypeMismatch,
    /// A step checks a list the bundle's `ListUse` does not assign.
    ListNotAssigned,
    /// A solution in the authoring form (streams, library, `server.yaml`)
    /// that does not compile: a wrong shape or a missing part.
    Authoring,
    /// A stream calls a library resource that does not exist.
    UnknownResource,
    /// A resource reads a field no earlier processor writes.
    UnmetRead,
    /// A processor in a `branch` lane reads a field another lane writes.
    LaneRead,
    /// Warning: a formula set or resource of the library no stream uses.
    UnusedLibraryEntry,
    /// Warning: a contribution time visibly not in its profile type's
    /// `timeUnit`.
    ProfileTimeUnit,
    /// Warning: a YAML file under `library/` that is no library document
    /// and that no include or reference names.
    UnreferencedLibraryFile,
    /// Warning: a library function without `returns`, `blank` or a
    /// parameter's `type`: the catalog and the glossary show them.
    IncompleteLibraryFunction,
}

impl Code {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Io => "io",
            Self::Yaml => "yaml",
            Self::ApiVersion => "api-version",
            Self::Name => "name",
            Self::Spec => "spec",
            Self::Duplicate => "duplicate",
            Self::MissingRef => "missing-ref",
            Self::MissingFile => "missing-file",
            Self::Artifact => "artifact",
            Self::YamlDirective => "yaml-directive",
            Self::YamlAnchor => "yaml-anchor",
            Self::YamlAlias => "yaml-alias",
            Self::YamlTag => "yaml-tag",
            Self::YamlMergeKey => "yaml-merge-key",
            Self::YamlDuplicateKey => "yaml-duplicate-key",
            Self::YamlKey => "yaml-key",
            Self::YamlLimit => "yaml-limit",
            Self::Step => "step",
            Self::UnknownBlock => "unknown-block",
            Self::UnknownValue => "unknown-value",
            Self::LateValue => "late-value",
            Self::UnknownField => "unknown-field",
            Self::MissingInput => "missing-input",
            Self::MissingParam => "missing-param",
            Self::TypeMismatch => "type-mismatch",
            Self::ListNotAssigned => "list-not-assigned",
            Self::Authoring => "authoring",
            Self::UnknownResource => "unknown-resource",
            Self::UnmetRead => "unmet-read",
            Self::LaneRead => "lane-read",
            Self::UnusedLibraryEntry => "unused-library-entry",
            Self::ProfileTimeUnit => "profile-time-unit",
            Self::UnreferencedLibraryFile => "unreferenced-library-file",
            Self::IncompleteLibraryFunction => "incomplete-library-function",
        }
    }
}

impl fmt::Display for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A place in a file: 1-based line and column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Position {
    pub line: usize,
    pub column: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub code: Code,
    /// File and document, or resource, the problem belongs to.
    pub at: String,
    pub message: String,
    /// The file the problem is in, when known.
    pub file: Option<String>,
    /// Where in `file` the declaration is, when known.
    pub position: Option<Position>,
    /// The values the message names, for translation; empty for most codes.
    pub params: serde_json::Map<String, serde_json::Value>,
}

impl Diagnostic {
    pub fn new(code: Code, at: impl fmt::Display, message: impl Into<String>) -> Self {
        Self {
            code,
            at: at.to_string(),
            message: message.into(),
            file: None,
            position: None,
            params: serde_json::Map::new(),
        }
    }

    /// The same, pointing at `position` in `file`.
    #[must_use]
    pub fn located(mut self, file: &str, position: Option<Position>) -> Self {
        self.file = Some(file.to_owned());
        self.position = position;
        self
    }

    /// The same, with the values its message names (a JSON object).
    #[must_use]
    pub fn with_params(mut self, params: serde_json::Value) -> Self {
        if let serde_json::Value::Object(params) = params {
            self.params = params;
        }
        self
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (&self.file, self.position) {
            (Some(file), Some(p)) => write!(
                f,
                "{file}:{}:{}: [{}] {}",
                p.line, p.column, self.code, self.message
            ),
            _ => write!(f, "[{}] {}: {}", self.code, self.at, self.message),
        }
    }
}

/// A bundle that could not be loaded.
#[derive(Debug, thiserror::Error)]
pub struct LoadError {
    pub diagnostics: Vec<Diagnostic>,
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "invalid bundle ({} problems):", self.diagnostics.len())?;
        for diagnostic in &self.diagnostics {
            writeln!(f, "  {diagnostic}")?;
        }
        Ok(())
    }
}
