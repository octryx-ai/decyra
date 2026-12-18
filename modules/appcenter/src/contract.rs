//! The producer's contract constants (`contract`): the domain each signed
//! text starts with, the producer's source ids and the prefixes the hash
//! frames start with. They come from the bundle, never from the code: each
//! content pulled needs its part. A hash prefix is given without its
//! terminating NUL byte, which is added. What the rule engine itself defines
//! (its id and release) and the frame layouts (their versions) stay in code.

use serde::Deserialize;

use crate::source::Content;

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Contract {
    /// Needed with `pull: [rules]`.
    pub rules: Option<RulesContract>,
    /// Needed with `pull: [tenants]`.
    pub tenants: Option<TenantsContract>,
    /// Needed with `pull: [tree]`.
    pub tree: Option<TreeContract>,
    /// Needed with `pull: [lists]`.
    pub lists: Option<ListsContract>,
    /// Needed with `pull: [tenantConfig]`.
    #[serde(rename = "tenantConfig")]
    pub tenant_config: Option<TenantConfigContract>,
}

/// The rule wire v2: signature, producer and the frames of its digests.
#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct RulesContract {
    /// The first line of the signed text.
    pub signature_domain: String,
    /// The producer's id, in the manifest and the generation frame.
    pub source_id: String,
    pub list_hash_prefix: String,
    pub score_bounds_hash_prefix: String,
    pub decides_hash_prefix: String,
    pub tenant_scope_hash_prefix: String,
    pub snapshot_hash_prefix: String,
    pub generation_hash_prefix: String,
    /// The prefix of the frame over `effective` (which rule set each tenant
    /// runs per template). Without it the mapping is not read, and rule
    /// sets cannot be picked by template.
    pub effective_hash_prefix: Option<String>,
}

/// The tenant enrichment table.
#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct TenantsContract {
    /// The first line of the signed text.
    pub signature_domain: String,
    /// The producer's id in the generation frame.
    pub source_id: String,
    /// The prefix of each row's hash frame.
    pub row_hash_prefix: String,
    /// The prefix of the frame over all rows (`rowDigest`).
    pub row_digest_hash_prefix: String,
    /// The prefix of the generation digest's frame.
    pub generation_hash_prefix: String,
}

/// The tenant tree (not signed; its digests are recomputed).
#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct TreeContract {
    /// The producer's id in the generation frame.
    pub source_id: String,
    /// The prefix of the frame over all tenants (`tenantDigest`).
    pub tenant_digest_hash_prefix: String,
    /// The prefix of the generation digest's frame.
    pub generation_hash_prefix: String,
}

/// The lists snapshot.
#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct ListsContract {
    /// The first line of the signed text.
    pub signature_domain: String,
    /// The prefix of each entry's hash frame.
    pub entry_hash_prefix: String,
    /// The prefix of each list's version frame.
    pub version_hash_prefix: String,
    /// The prefix of the generation digest's frame.
    pub generation_hash_prefix: String,
    /// The prefix of the generation digest's frame of a snapshot filtered
    /// to the lists the bundle assigns (`ListUse`); needed only then.
    pub filtered_generation_hash_prefix: Option<String>,
}

/// A signed per-tenant configuration document.
#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct TenantConfigContract {
    /// Where the runtime port serves it (live), e.g. `/api/…/snapshot`.
    pub path: String,
    /// The document's `schema` value.
    pub schema: String,
    /// The first line of the signed text.
    pub signature_domain: String,
    /// The producer's id in the generation digest's text.
    pub source_id: String,
    /// The first line of the generation digest's text (no NUL: the
    /// document frames text, not bytes).
    pub generation_hash_prefix: String,
    /// Fields of an entry its digest does not cover (e.g. who approved).
    #[serde(default)]
    pub unsigned_fields: Vec<String>,
}

/// A hash prefix as the frame starts with it: the text, then NUL.
pub(crate) fn prefix(text: &str) -> Vec<u8> {
    let mut bytes = text.as_bytes().to_vec();
    bytes.push(0);
    bytes
}

impl Contract {
    /// Every pulled content has its part, and every value is one line of
    /// text without NUL.
    pub fn check(&self, pull: &[Content]) -> Result<(), String> {
        let needed = [
            (Content::Rules, "rules", self.rules.is_some()),
            (Content::Tenants, "tenants", self.tenants.is_some()),
            (Content::Tree, "tree", self.tree.is_some()),
            (Content::Lists, "lists", self.lists.is_some()),
            (
                Content::TenantConfig,
                "tenantConfig",
                self.tenant_config.is_some(),
            ),
        ];
        if let Some((_, part, _)) = needed.iter().find(|(c, _, has)| pull.contains(c) && !has) {
            return Err(format!("contract.{part} is needed to pull {part}"));
        }
        let bad = |v: &&String| v.is_empty() || v.contains(['\0', '\n', '\r']);
        match self.values().into_iter().find(bad) {
            Some(value) => Err(format!(
                "contract: '{value}' must be one line of text without NUL"
            )),
            None => Ok(()),
        }
    }

    fn values(&self) -> Vec<&String> {
        let mut values = Vec::new();
        if let Some(r) = &self.rules {
            values.extend([&r.signature_domain, &r.source_id, &r.list_hash_prefix]);
            values.extend([&r.score_bounds_hash_prefix, &r.decides_hash_prefix]);
            values.extend([&r.tenant_scope_hash_prefix, &r.snapshot_hash_prefix]);
            values.push(&r.generation_hash_prefix);
            values.extend(&r.effective_hash_prefix);
        }
        if let Some(t) = &self.tenants {
            values.extend([&t.signature_domain, &t.source_id, &t.row_hash_prefix]);
            values.extend([&t.row_digest_hash_prefix, &t.generation_hash_prefix]);
        }
        if let Some(t) = &self.tree {
            values.extend([&t.source_id, &t.tenant_digest_hash_prefix]);
            values.push(&t.generation_hash_prefix);
        }
        if let Some(l) = &self.lists {
            values.extend([&l.signature_domain, &l.entry_hash_prefix]);
            values.extend([&l.version_hash_prefix, &l.generation_hash_prefix]);
            values.extend(&l.filtered_generation_hash_prefix);
        }
        if let Some(c) = &self.tenant_config {
            values.extend([&c.path, &c.schema, &c.signature_domain, &c.source_id]);
            values.push(&c.generation_hash_prefix);
            values.extend(&c.unsigned_fields);
        }
        values
    }
}
