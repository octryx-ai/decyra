//! What a datasource module may use while connecting: the bundle's files,
//! its own name and the lists the bundle assigns to it (`ListUse`).

/// What a datasource module may use while connecting.
pub struct ConnectCx<'a> {
    files: &'a (dyn Fn(&str) -> Option<&'a [u8]> + Sync),
    paths: Option<&'a (dyn Fn() -> Vec<&'a str> + Sync)>,
    name: &'a str,
    lists: Option<&'a [String]>,
}

impl<'a> ConnectCx<'a> {
    /// `files` gives the content of a bundle file, text or binary.
    pub fn new(files: &'a (dyn Fn(&str) -> Option<&'a [u8]> + Sync)) -> Self {
        Self {
            files,
            paths: None,
            name: "",
            lists: None,
        }
    }

    /// The same, able to list the bundle's paths (`paths_under`).
    #[must_use]
    pub fn with_paths(self, paths: &'a (dyn Fn() -> Vec<&'a str> + Sync)) -> Self {
        Self {
            paths: Some(paths),
            ..self
        }
    }

    /// The same, for the datasource named `name`.
    #[must_use]
    pub fn named(self, name: &'a str) -> Self {
        Self { name, ..self }
    }

    /// The same, with the lists the bundle's `ListUse` assigns to this
    /// datasource (unique, sorted by UTF-8 bytes).
    #[must_use]
    pub fn with_lists(self, lists: &'a [String]) -> Self {
        Self {
            lists: Some(lists),
            ..self
        }
    }

    /// The datasource's name in the bundle (labels of its series).
    pub fn datasource(&self) -> &'a str {
        self.name
    }

    /// The lists assigned to this datasource, unique and sorted by UTF-8
    /// bytes; `None` when the bundle's `ListUse` names none of its lists
    /// (or there is none): then the datasource delivers every list.
    pub fn assigned_lists(&self) -> Option<&'a [String]> {
        self.lists
    }

    /// A text bundle file, e.g. a snapshot exported from the authoring system.
    pub fn file(&self, path: &str) -> Result<&'a str, String> {
        std::str::from_utf8(self.file_bytes(path)?)
            .map_err(|_| format!("file '{path}' is not text"))
    }

    /// Any bundle file, e.g. a database.
    pub fn file_bytes(&self, path: &str) -> Result<&'a [u8], String> {
        (self.files)(path).ok_or_else(|| format!("file '{path}' not found"))
    }

    /// The bundle paths in folder `dir` and below, sorted; none when the
    /// caller cannot list them.
    pub fn paths_under(&self, dir: &str) -> Vec<&'a str> {
        let prefix = format!("{}/", dir.trim_end_matches('/'));
        let mut paths: Vec<&str> = self.paths.map_or_else(Vec::new, |all| all());
        paths.retain(|p| p.starts_with(&prefix));
        paths.sort_unstable();
        paths
    }
}
