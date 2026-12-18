//! Keep the native workbench independent of compiler implementation metadata.
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub fn catalog(files: &BTreeMap<String, String>) -> Result<Value, String> {
    let mut catalog: Value =
        serde_json::from_str(include_str!("catalogue.json")).map_err(|e| e.to_string())?;
    for (path, text) in files.iter().filter(|(path, _)| crate::is_library(path)) {
        let library = decyra_model::data_file::parse(path, text)?;
        for item in library["functions"].as_array().ok_or("missing functions")? {
            let function = entry(item, &library)?;
            let categories = catalog["categories"]
                .as_array_mut()
                .ok_or("missing categories")?;
            if !categories.contains(&function["category"]) {
                categories.push(function["category"].clone());
            }
            catalog["functions"]
                .as_array_mut()
                .ok_or("missing functions")?
                .push(function);
        }
    }
    Ok(catalog)
}
fn entry(item: &Value, library: &Value) -> Result<Value, String> {
    let name = item["name"].as_str().ok_or("missing name")?;
    let mut params = item["params"].as_array().cloned().unwrap_or_default();
    let mut names = Vec::new();
    for p in &mut params {
        let optional = p["optional"] == true;
        let key = p["name"].as_str().ok_or("missing parameter name")?;
        names.push(if optional {
            format!("[{key}]")
        } else {
            key.to_owned()
        });
        p["kind"] = json!(if optional { "optional" } else { "required" });
        if p["type"].is_null() {
            p["type"] = json!("any");
        }
    }
    let kind = ["formula", "set", "block"]
        .into_iter()
        .find(|k| item.get(*k).is_some())
        .unwrap_or("unsupported");
    let mut implementation = json!({"kind":kind});
    if kind == "block" {
        implementation["block"] = item["block"].clone();
    }
    if kind == "formula" {
        implementation["body"] = item["formula"].clone();
    }
    if kind == "set" {
        implementation["set"] = item["set"].clone();
        implementation["outputs"] = item["outputs"].clone();
    }
    Ok(
        json!({"name":name,"signature":format!("{name}({})",names.join(", ")),"params":params,
 "category":item["category"].as_str().unwrap_or("library"),"returns":item["returns"].as_str().unwrap_or("any"),
 "description":item["description"],"blank":item["blank"].as_str().unwrap_or_default(),
 "examples":item["examples"].as_array().cloned().unwrap_or_default(),"origin":"library","library":library["library"],
 "version":library["version"],"scope":library["unit"],"implementation":implementation}),
    )
}
