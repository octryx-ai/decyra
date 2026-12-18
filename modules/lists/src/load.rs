//! A list folder checked and read: the manifest (optional), its signature
//! against pinned keys (optional), the digest of each list file, then the
//! rows. Any integrity failure refuses the whole folder; rows that cannot
//! be read are listed (the source refuses them too, the tools report them).

use std::collections::{BTreeMap, HashSet};

use decyra_sdk::sha256_hex;

use crate::contract::Format;
use crate::contract::{ListMeta, MANIFEST, Manifest, SIGNATURE};
use crate::folder::{Folder, list_name};
use crate::index::{Declared, ListIndex, Match};
use crate::normalize::Fold;
use crate::parse::{Invalid, Row, rows};

/// What a folder must prove before it is used.
#[derive(Debug, Clone, Default)]
pub struct Integrity {
    /// Pinned Ed25519 public keys (hex) by key id; any key requires the
    /// manifest to be signed.
    pub signing_keys: BTreeMap<String, String>,
    /// The first line of the signed text.
    pub signature_domain: Option<String>,
    /// Every list file must be pinned by `sha256` in the manifest.
    pub require_digests: bool,
    /// Only these lists are read, and each must be in the folder (the
    /// bundle's `ListUse`); `None`: every list.
    pub assigned: Option<Vec<String>>,
    /// The source's key rules (formats by key type, sensitive keys).
    pub keys: crate::policy::KeyPolicy,
}

#[derive(Debug, Clone)]
pub struct LoadedList {
    pub name: String,
    pub file: String,
    pub meta: ListMeta,
    /// The first 16 hex characters of the file's SHA-256.
    pub version: String,
    pub rows: Vec<Row>,
}

#[derive(Debug, Clone)]
pub struct Loaded {
    /// The digest over every file of the folder.
    pub generation: String,
    pub lists: Vec<LoadedList>,
    pub invalid: Vec<Invalid>,
    /// The key rules it was read with.
    pub keys: crate::policy::KeyPolicy,
}

/// Checks and reads `folder`; fails on any integrity problem.
pub fn load(folder: &Folder, integrity: &Integrity) -> Result<Loaded, String> {
    let manifest = folder
        .manifest
        .as_deref()
        .map(Manifest::parse)
        .transpose()?;
    let signed = !integrity.signing_keys.is_empty();
    if signed {
        verify(folder, integrity)?;
    }
    let pinned = signed || integrity.require_digests;
    if pinned && manifest.is_none() {
        return Err(format!("{MANIFEST} is needed to pin the list files"));
    }
    let metas = assigned(metas(folder, manifest)?, integrity.assigned.as_deref())?;
    let mut loaded = Loaded {
        generation: folder.digest(),
        lists: Vec::new(),
        invalid: Vec::new(),
        keys: integrity.keys.clone(),
    };
    for (name, mut meta) in metas {
        meta.key_formats.clone_from(&integrity.keys.formats);
        let (list, invalid) = read_list(folder, name, meta, pinned)?;
        loaded.invalid.extend(invalid);
        loaded.lists.push(list);
    }
    Ok(loaded)
}

/// One list file, its digest checked against the manifest.
fn read_list(
    folder: &Folder,
    name: String,
    meta: ListMeta,
    pinned: bool,
) -> Result<(LoadedList, Vec<Invalid>), String> {
    let content = &folder.files[&meta.file];
    let sha = sha256_hex(content);
    match &meta.sha256 {
        Some(want) if !want.eq_ignore_ascii_case(&sha) => {
            return Err(format!("{}: sha256 does not match the manifest", meta.file));
        }
        None if pinned => return Err(format!("{}: no sha256 in the manifest", meta.file)),
        _ => {}
    }
    let (mut rows, invalid) = rows(&name, &meta.file, content, &meta);
    let version = sha[..16].to_owned();
    for row in &mut rows {
        row.entry.list_version = Some(version.clone());
    }
    let file = meta.file.clone();
    let list = LoadedList {
        name,
        file,
        meta,
        version,
        rows,
    };
    Ok((list, invalid))
}

/// The manifest's signature (`manifest.sig`) over domain, key id and the
/// SHA-256 of the manifest's bytes.
fn verify(folder: &Folder, integrity: &Integrity) -> Result<(), String> {
    let manifest = folder
        .manifest
        .as_deref()
        .ok_or(format!("{MANIFEST} must be signed"))?;
    let signature = folder
        .signature
        .as_deref()
        .ok_or(format!("{SIGNATURE} is missing"))?;
    let signature: serde_json::Value =
        serde_json::from_slice(signature).map_err(|e| format!("{SIGNATURE}: {e}"))?;
    let domain = integrity
        .signature_domain
        .as_deref()
        .ok_or("no signature domain")?;
    let digest = sha256_hex(manifest);
    decyra_sdk::signed::verify_lines(
        Some(&signature),
        domain,
        &digest,
        Vec::new(),
        &integrity.signing_keys,
    )
    .map_err(|code| format!("{SIGNATURE}: {code}"))
}

/// The lists the bundle assigns, each of which must be there.
fn assigned(
    mut metas: Vec<(String, ListMeta)>,
    names: Option<&[String]>,
) -> Result<Vec<(String, ListMeta)>, String> {
    let Some(names) = names else {
        return Ok(metas);
    };
    if let Some(missing) = names.iter().find(|n| !metas.iter().any(|(m, _)| m == *n)) {
        return Err(format!(
            "list '{missing}' is assigned by the ListUse but not in the folder"
        ));
    }
    metas.retain(|(name, _)| names.contains(name));
    Ok(metas)
}

/// Each list with its declaration: from the manifest, which must name
/// every list file; without one, each file is a list of its name.
fn metas(folder: &Folder, manifest: Option<Manifest>) -> Result<Vec<(String, ListMeta)>, String> {
    let Some(manifest) = manifest else {
        let mut names = HashSet::new();
        return (folder.files.keys())
            .map(|file| {
                let name = list_name(file).unwrap_or(file).to_owned();
                if !names.insert(name.clone()) {
                    return Err(format!("list '{name}' has two files"));
                }
                let meta = ListMeta {
                    file: file.clone(),
                    ..ListMeta::default()
                };
                Ok((name, meta))
            })
            .collect();
    };
    let named: HashSet<&str> = manifest.lists.values().map(|m| m.file.as_str()).collect();
    if let Some(file) = folder.files.keys().find(|f| !named.contains(f.as_str())) {
        return Err(format!("{file}: not in the manifest"));
    }
    for meta in manifest.lists.values() {
        if !folder.files.contains_key(&meta.file) || list_name(&meta.file).is_none() {
            return Err(format!("{MANIFEST}: no list file '{}'", meta.file));
        }
    }
    Ok(manifest.lists.into_iter().collect())
}

impl Loaded {
    /// The index of a folder whose every row was read and whose entry ids
    /// are unique; otherwise the first problems.
    pub fn index(self) -> Result<ListIndex, String> {
        if let Some(bad) = self.invalid.first() {
            let more = self.invalid.len() - 1;
            return Err(format!(
                "{}: {} ({more} more invalid rows)",
                bad.at, bad.message
            ));
        }
        let declared = (self.lists.iter())
            .map(|l| Declared {
                list: l.name.clone(),
                how: l.meta.how,
                fold: (!l.meta.normalize.is_empty()).then(|| Fold::new(&l.meta.normalize)),
                format: (l.meta.format).or(match l.meta.how {
                    Some(Match::Cidr) => Some(Format::Cidr),
                    Some(Match::Range) => Some(Format::Range),
                    _ => None,
                }),
            })
            .collect();
        let mut ids = HashSet::new();
        let mut entries = Vec::new();
        for row in self.lists.into_iter().flat_map(|l| l.rows) {
            if !ids.insert(row.entry.id.clone()) {
                let id = self.keys.sensitive.shown(&row.entry.id);
                return Err(format!("{}: duplicate entry_id '{id}'", row.at));
            }
            entries.push(row.entry);
        }
        Ok(ListIndex::new(self.generation, entries)
            .with_defaults(declared)
            .with_keys(self.keys))
    }
}
