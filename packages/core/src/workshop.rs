//! A bounded, in-memory Fabric recipe-mod builder. Input JARs are data, never executables.
use std::collections::{BTreeMap, HashSet};
use std::io::{Cursor, Read, Write};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

use crate::{Error, Result};

pub const MAX_JAR: usize = 32 * 1024 * 1024;
/// Both catalogs are queried against the exact bytes that were inspected, never a later file at the same path.
pub fn fingerprints(bytes: &[u8]) -> (String, u32) {
    use sha1::{Digest, Sha1};
    (
        hex::encode(Sha1::digest(bytes)),
        crate::content::murmur2::fingerprint(bytes),
    )
}
const MAX_ENTRIES: usize = 4096;
const MAX_TEXT: usize = 64 * 1024;
const MAX_RECIPES: usize = 32;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Target {
    #[serde(rename = "1.20.1")]
    V120,
    #[serde(rename = "1.21.1")]
    V121,
}
impl Target {
    pub fn version(self) -> &'static str {
        match self {
            Self::V120 => "1.20.1",
            Self::V121 => "1.21.1",
        }
    }
    fn directory(self) -> &'static str {
        match self {
            Self::V120 => "recipes",
            Self::V121 => "recipe",
        }
    }
    fn result_key(self) -> &'static str {
        match self {
            Self::V120 => "item",
            Self::V121 => "id",
        }
    }
}

/// This is the entire tool language offered to the model. No paths, URLs, commands or Java code.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Blueprint {
    pub id: String,
    pub recipes: Vec<Recipe>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recipe {
    pub name: String,
    pub ingredients: Vec<Ingredient>,
    pub item: String,
    pub count: u8,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ingredient {
    pub item: String,
    pub count: u8,
}

fn error(msg: &str) -> Error {
    Error::Other(msg.to_owned())
}
fn name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'_' | b'-'))
}
fn item(s: &str) -> bool {
    s.split_once(':')
        .is_some_and(|(namespace, id)| name(namespace) && name(id))
}
fn valid_id(s: &str) -> bool {
    (2..=64).contains(&s.len()) && name(s) && s.as_bytes()[0].is_ascii_lowercase()
}

#[derive(Clone, PartialEq)]
pub struct Project {
    manifest: Value,
    // Recipes are kept in 1.20.1 form in memory; their registry paths stay stable across ports.
    recipes: BTreeMap<String, Value>,
    notices: BTreeMap<String, Vec<u8>>,
}

impl Project {
    pub fn id(&self) -> &str {
        self.manifest["id"].as_str().expect("validated Fabric ID")
    }
    pub fn recipe_previews(&self) -> Vec<String> {
        self.recipes
            .values()
            .map(|r| {
                let mut inputs = BTreeMap::new();
                for part in r["ingredients"].as_array().expect("validated ingredients") {
                    *inputs
                        .entry(part["item"].as_str().expect("validated item"))
                        .or_insert(0) += 1;
                }
                let inputs = inputs
                    .iter()
                    .map(|(item, n)| format!("{n} × {item}"))
                    .collect::<Vec<_>>()
                    .join(" + ");
                format!(
                    "{inputs} → {} × {}",
                    r["result"]
                        .get("count")
                        .and_then(Value::as_u64)
                        .unwrap_or(1),
                    r["result"]["item"].as_str().expect("validated output")
                )
            })
            .collect()
    }

    pub fn from_blueprint(input: Blueprint) -> Result<Self> {
        if !valid_id(&input.id) || !(1..=MAX_RECIPES).contains(&input.recipes.len()) {
            return Err(error("Invalid mod ID or recipe count"));
        }
        let mut recipes = BTreeMap::new();
        for r in input.recipes {
            if !name(&r.name)
                || !(1..=9).contains(&r.ingredients.len())
                || !r
                    .ingredients
                    .iter()
                    .all(|i| item(&i.item) && (1..=9).contains(&i.count))
                || r.ingredients
                    .iter()
                    .map(|i| usize::from(i.count))
                    .sum::<usize>()
                    > 9
                || !item(&r.item)
                || !(1..=64).contains(&r.count)
            {
                return Err(error("Invalid recipe name, ingredients or output"));
            }
            let ingredients: Vec<_> = r
                .ingredients
                .iter()
                .flat_map(|i| std::iter::repeat_n(json!({"item":i.item}), usize::from(i.count)))
                .collect();
            let value = json!({"type":"minecraft:crafting_shapeless", "ingredients":ingredients, "result":{"item":r.item,"count":r.count}});
            if recipes
                .insert(format!("{}:{}", input.id, r.name), value)
                .is_some()
            {
                return Err(error("Duplicate recipe ID"));
            }
        }
        Ok(Self {
            manifest: json!({"schemaVersion":1,"id":input.id,"version":"1.0.0","environment":"*","depends":{"fabricloader":">=0.15.0"}}),
            recipes,
            notices: BTreeMap::new(),
        })
    }

    /// Copy only a known passive format. Never silently drop a class, asset, signature or dependency.
    pub fn import(bytes: &[u8]) -> Result<Self> {
        let mut jar = open_jar(bytes)?;
        let mut manifest = None;
        let mut recipes = BTreeMap::new();
        let mut notices = BTreeMap::new();
        let mut names = HashSet::new();
        for idx in 0..jar.len() {
            let mut file = jar
                .by_index(idx)
                .map_err(|_| error("Unreadable JAR entry"))?;
            if file.is_dir() {
                continue;
            }
            let path = file.name()?.into_owned();
            if path.len() > 256 || !names.insert(path.clone()) {
                return Err(error("Invalid or duplicate JAR entry"));
            }
            if path.ends_with(".class") {
                return Err(error(
                    "This mod needs a Java toolchain; its bytecode was not run or repackaged",
                ));
            }
            if file.size() > MAX_TEXT as u64 {
                return Err(error("Entry exceeds the recipe workshop limit"));
            }
            if names.len() > MAX_RECIPES + 5 {
                return Err(error("Too many files for a recipe mod"));
            }
            let mut data = Vec::new();
            (&mut file)
                .take(MAX_TEXT as u64 + 1)
                .read_to_end(&mut data)
                .map_err(|_| error("Unreadable JAR entry"))?;
            if data.len() > MAX_TEXT {
                return Err(error("Entry exceeds the recipe workshop limit"));
            }
            if path == "fabric.mod.json" {
                let mut m: Value = serde_json::from_slice(&data)
                    .map_err(|_| error("Invalid Fabric descriptor"))?;
                let obj = m
                    .as_object_mut()
                    .ok_or_else(|| error("Invalid Fabric descriptor"))?;
                if !obj.keys().all(|k| {
                    matches!(
                        k.as_str(),
                        "schemaVersion"
                            | "id"
                            | "version"
                            | "name"
                            | "description"
                            | "authors"
                            | "contributors"
                            | "contact"
                            | "license"
                            | "environment"
                            | "depends"
                    )
                }) || obj.get("schemaVersion") != Some(&json!(1))
                    || !obj.get("id").and_then(Value::as_str).is_some_and(valid_id)
                    || !obj
                        .get("version")
                        .and_then(Value::as_str)
                        .is_some_and(|v| !v.is_empty())
                {
                    return Err(error(
                        "Unsupported Fabric descriptor; the original was not changed",
                    ));
                }
                let deps = obj
                    .entry("depends")
                    .or_insert_with(|| json!({}))
                    .as_object_mut()
                    .ok_or_else(|| error("Invalid dependencies"))?;
                if !deps
                    .keys()
                    .all(|k| matches!(k.as_str(), "minecraft" | "fabricloader"))
                {
                    return Err(error(
                        "This mod has dependencies the recipe workshop cannot port",
                    ));
                }
                deps.remove("minecraft");
                manifest = Some(m);
            } else if matches!(
                path.as_str(),
                "LICENSE" | "LICENSE.txt" | "NOTICE" | "NOTICE.txt"
            ) {
                notices.insert(path, data);
            } else {
                let parts: Vec<_> = path.split('/').collect();
                let ["data", ns, dir, file] = parts.as_slice() else {
                    return Err(error(
                        "Unsupported mod content; nothing was dropped or repackaged",
                    ));
                };
                let id = file
                    .strip_suffix(".json")
                    .filter(|id| name(id))
                    .ok_or_else(|| error("Unsupported recipe path"))?;
                let source = match *dir {
                    "recipes" => Target::V120,
                    "recipe" => Target::V121,
                    _ => return Err(error("Unsupported mod resource")),
                };
                if !name(ns) || recipes.len() == MAX_RECIPES {
                    return Err(error("Invalid recipe namespace or count"));
                }
                let mut r: Value =
                    serde_json::from_slice(&data).map_err(|_| error("Invalid recipe JSON"))?;
                validate_recipe(&r, source)?;
                let result = r["result"].as_object_mut().expect("validated result");
                let output = result.remove(source.result_key()).expect("validated item");
                result.insert("item".into(), output);
                if recipes.insert(format!("{ns}:{id}"), r).is_some() {
                    return Err(error("Duplicate recipe ID"));
                }
            }
        }
        if recipes.is_empty() {
            return Err(error("No supported shapeless recipes in this mod"));
        }
        Ok(Self {
            manifest: manifest.ok_or_else(|| error("No Fabric descriptor in this JAR"))?,
            recipes,
            notices,
        })
    }

    /// Test the actual artifact, not just the AI response. A failing round trip yields no export.
    pub fn build(&self, target: Target) -> Result<Vec<u8>> {
        let mut jar = ZipWriter::new(Cursor::new(Vec::new()));
        let mut write = |path: &str, data: &[u8]| -> Result<()> {
            jar.start_file(path, SimpleFileOptions::default())
                .map_err(|_| error("Cannot create JAR entry"))?;
            jar.write_all(data)
                .map_err(|_| error("Cannot write JAR entry"))
        };
        let mut manifest = self.manifest.clone();
        manifest["depends"]["minecraft"] = json!(target.version());
        write(
            "fabric.mod.json",
            &serde_json::to_vec(&manifest).map_err(|_| error("Invalid descriptor"))?,
        )?;
        for (key, recipe) in &self.recipes {
            let (ns, id) = key.split_once(':').expect("validated registry path");
            let mut r = recipe.clone();
            let result = r["result"].as_object_mut().expect("validated result");
            let output = result.remove("item").expect("validated item");
            result.insert(target.result_key().into(), output);
            validate_recipe(&r, target)?;
            write(
                &format!("data/{ns}/{}/{id}.json", target.directory()),
                &serde_json::to_vec(&r).map_err(|_| error("Invalid recipe"))?,
            )?;
        }
        for (path, bytes) in &self.notices {
            write(path, bytes)?;
        }
        let bytes = jar
            .finish()
            .map_err(|_| error("Cannot finish JAR"))?
            .into_inner();
        if Self::import(&bytes)? != *self {
            return Err(error("Built JAR failed its recipe round-trip check"));
        }
        Ok(bytes)
    }
}

fn validate_recipe(r: &Value, target: Target) -> Result<()> {
    let valid = r.as_object().is_some_and(|obj| {
        obj.keys().all(|k| {
            matches!(
                k.as_str(),
                "type" | "group" | "category" | "ingredients" | "result"
            )
        })
    }) && r["type"] == "minecraft:crafting_shapeless"
        && r.get("group").is_none_or(Value::is_string)
        && r.get("category").is_none_or(|v| {
            matches!(
                v.as_str(),
                Some("building" | "redstone" | "equipment" | "misc")
            )
        })
        && r["ingredients"].as_array().is_some_and(|a| {
            (1..=9).contains(&a.len())
                && a.iter().all(|v| {
                    v.as_object().is_some_and(|o| o.len() == 1)
                        && v.get("item").and_then(Value::as_str).is_some_and(item)
                })
        })
        && r["result"].as_object().is_some_and(|o| {
            o.keys().all(|k| k == target.result_key() || k == "count")
                && o.get(target.result_key())
                    .and_then(Value::as_str)
                    .is_some_and(item)
                && o.get("count")
                    .is_none_or(|n| n.as_u64().is_some_and(|n| (1..=64).contains(&n)))
        });
    if !valid {
        return Err(error(
            "Only simple shapeless crafting recipes without custom components can be ported",
        ));
    }
    let registry = match target {
        Target::V120 => include_str!("workshop-items/1.20.1.txt"),
        Target::V121 => include_str!("workshop-items/1.21.1.txt"),
    };
    let ingredients = r["ingredients"].as_array().expect("validated ingredients");
    for id in ingredients
        .iter()
        .map(|v| &v["item"])
        .chain([&r["result"][target.result_key()]])
    {
        let id = id.as_str().expect("validated item");
        if !id
            .strip_prefix("minecraft:")
            .is_some_and(|name| name != "air" && registry.lines().any(|entry| entry == name))
        {
            return Err(error(&format!(
                "Unknown crafting item for Minecraft {}: {id}",
                target.version()
            )));
        }
    }
    Ok(())
}
fn open_jar(bytes: &[u8]) -> Result<ZipArchive<Cursor<&[u8]>>> {
    if bytes.len() > MAX_JAR {
        return Err(error("JAR exceeds 32 MiB"));
    }
    let jar = ZipArchive::new(Cursor::new(bytes)).map_err(|_| error("Invalid JAR archive"))?;
    if jar.len() > MAX_ENTRIES {
        return Err(error("Too many JAR entries"));
    }
    Ok(jar)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample() -> Project {
        Project::from_blueprint(serde_json::from_value(json!({"id":"demo","recipes":[{"name":"ice","item":"minecraft:ice","count":2,"ingredients":[{"item":"minecraft:snowball","count":1}]}]})).unwrap()).unwrap()
    }
    #[test]
    fn refuses_items_absent_on_the_target() {
        let mut p = sample();
        p.recipes.values_mut().next().unwrap()["result"]["item"] = json!("minecraft:mace");
        assert!(p.build(Target::V120).is_err());
        assert!(p.build(Target::V121).is_ok());
        p.recipes.values_mut().next().unwrap()["result"]["item"] =
            json!("minecraft:imaginary_ingot");
        assert!(p.build(Target::V121).is_err());
    }
    #[test]
    fn ports_in_both_directions_and_checks_actual_entries() {
        let project = sample();
        for target in [Target::V120, Target::V121] {
            let bytes = project.build(target).unwrap();
            let port = Project::import(&bytes).unwrap();
            assert!(project == port);
            let mut archive = open_jar(&bytes).unwrap();
            let path = format!("data/demo/{}/ice.json", target.directory());
            let recipe: Value = serde_json::from_reader(archive.by_name(&path).unwrap()).unwrap();
            assert_eq!(recipe["result"][target.result_key()], "minecraft:ice");
            let manifest: Value =
                serde_json::from_reader(archive.by_name("fabric.mod.json").unwrap()).unwrap();
            assert_eq!(manifest["depends"]["minecraft"], target.version());
        }
    }
    #[test]
    fn refuses_unsupported_content_instead_of_stripping_it() {
        for name in [
            "mod.class",
            "data/demo/functions/hello.mcfunction",
            "META-INF/TEST.SF",
        ] {
            let bytes = sample().build(Target::V120).unwrap();
            let mut jar = ZipWriter::new_append(Cursor::new(bytes)).unwrap();
            jar.start_file(name, SimpleFileOptions::default()).unwrap();
            let bytes = jar.finish().unwrap().into_inner();
            assert!(Project::import(&bytes).is_err());
        }
    }
}
