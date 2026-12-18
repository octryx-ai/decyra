//! Registry entries of digests, byte encodings and name-based ids:
//! `HASH`, `RECODE`, `FROM_BASE64`, `UUID5`.

use serde_json::json;

use super::{Function, Ty, func};

pub(super) fn functions() -> Vec<Function> {
    let mut all = digests();
    all.extend(encodings());
    all
}

fn encodings() -> Vec<Function> {
    vec![
        func("RECODE", "text")
            .param("text", Ty::Text)
            .param("from", Ty::Text)
            .param("to", Ty::Text)
            .returns(Ty::Text)
            .blank("A blank or empty text gives blank; text that is not valid in `from` gives blank.")
            .describe("The bytes the text stands for in `from`, written in `to`. Encodings: `hex` (read in either case, written in lower case), `base64` (padded), `base64url` (unpadded), `base32`.")
            .example("RECODE(\"48656c6c6f\", \"hex\", \"base64\")", json!("SGVsbG8="))
            .example("RECODE(\"SGVsbG8=\", \"base64\", \"hex\")", json!("48656c6c6f"))
            .example("RECODE(\"xyz\", \"hex\", \"base64\")", json!(null))
            .native("formula_recode"),
        func("FROM_BASE64", "text")
            .param("text", Ty::Text)
            .returns(Ty::Text)
            .blank("A blank text gives blank; text that is no base64 or no UTF-8 gives blank.")
            .describe("Base64 in either alphabet (`+/` or `-_`), padding optional, decoded as UTF-8 text.")
            .example("FROM_BASE64(\"SGVsbG8=\")", json!("Hello"))
            .example("FROM_BASE64(\"SGVsbG8\")", json!("Hello"))
            .native("formula_from_base64"),
    ]
}

fn digests() -> Vec<Function> {
    vec![
        func("HASH", "text")
            .param("text", Ty::Text)
            .param("algorithm", Ty::Text)
            .param("encoding", Ty::Text)
            .optional("charset", Ty::Text, "\"utf8\"")
            .returns(Ty::Text)
            .blank("A blank text gives blank.")
            .describe("The digest of the text: `algorithm` `md5` or `sha256`, `encoding` `hex` (lower case) or `base64` (padded), over the text's bytes in `charset` `utf8` (default) or `utf16be` (no byte-order mark).")
            .example("HASH(\"abc\", \"md5\", \"hex\")", json!("900150983cd24fb0d6963f7d28e17f72"))
            .example("HASH(\"abc\", \"sha256\", \"base64\")", json!("ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0="))
            .example("HASH(\"a\", \"md5\", \"hex\", \"utf16be\")", json!("760f753576f2955b0074758acb4d5fa6"))
            .native("formula_hash"),
        func("UUID5", "text")
            .param("namespace", Ty::Text)
            .param("name", Ty::Text)
            .returns(Ty::Text)
            .blank("A blank name gives blank.")
            .describe("The name-based UUID (version 5) of the name's UTF-8 bytes; `namespace` a UUID or `url`, `dns`, `oid`, `x500`.")
            .example("UUID5(\"url\", \"a\")", json!("e1407479-3136-56c0-9908-bb02fb0339e2"))
            .native("formula_uuid5"),
    ]
}
