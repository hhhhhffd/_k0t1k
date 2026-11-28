//! Loader descriptors are project data: neither Gradle nor mod code is executed to identify a mod.
use super::{Result, invalid, property_value, valid_target};
use crate::content::{Loader, modcompat::satisfies};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub(super) const FABRIC: &str = "fabric.mod.json";
pub(super) const QUILT: &str = "quilt.mod.json";
pub(super) const FORGE: &str = "META-INF/mods.toml";
pub(super) const NEOFORGE: &str = "META-INF/neoforge.mods.toml";

pub(super) fn known(name: &str) -> bool {
    matches!(name, FABRIC | QUILT | FORGE | NEOFORGE)
}
pub(super) fn native_path(loader: Loader, minecraft: &str) -> &'static str {
    match loader {
        Loader::Fabric => FABRIC,
        Loader::Quilt => QUILT,
        Loader::Forge => FORGE,
        // NeoForge MDKs before 1.20.5 still used the old filename.
        Loader::NeoForge if matches!(minecraft, "1.20.1" | "1.20.2" | "1.20.3" | "1.20.4") => FORGE,
        Loader::NeoForge => NEOFORGE,
    }
}
pub(super) fn source_name(path: &str) -> Option<&str> {
    let (set, kind, name) = super::source_root(path)?;
    (set != "test" && matches!(kind, "resources" | "templates") && known(name)).then_some(name)
}
pub(super) fn version_token(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-+".contains(&c))
        && !s.contains("..")
}
fn forge_id(s: &str) -> bool {
    super::valid_mod_id(s) && !s.contains('-')
}
fn id_ok(loader: Loader, s: &str) -> bool {
    if matches!(loader, Loader::Forge | Loader::NeoForge) {
        forge_id(s)
    } else {
        super::valid_mod_id(s)
    }
}
fn string<'a>(val: &'a Value, what: &str) -> Result<&'a str> {
    val.as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| invalid(format!("Missing or invalid {what}")))
}
fn row<'a>(m: &'a Value, id: &str) -> Option<&'a Vec<Value>> {
    m.get("dependencies")?.get(id)?.as_array()
}
fn required_fml(v: &Value) -> bool {
    v.get("mandatory").and_then(Value::as_bool) != Some(false)
        && v.get("type").is_none_or(|s| s.as_str() == Some("required"))
}
fn declared_fml_dep(m: &Value, id: &str, name: &str) -> bool {
    row(m, id).is_some_and(|rows| rows.iter().any(|r| r["modId"] == name && required_fml(r)))
}

pub(super) fn parse(
    path: &str,
    bytes: &[u8],
    props: &BTreeMap<String, String>,
) -> Result<(Loader, Value)> {
    if bytes.len() > super::MAX_FILE_BYTES {
        return Err(invalid("Mod descriptor exceeds size limit"));
    }
    match path {
        FABRIC => Ok((Loader::Fabric, serde_json::from_slice(bytes)?)),
        QUILT => Ok((Loader::Quilt, serde_json::from_slice(bytes)?)),
        FORGE | NEOFORGE => {
            let mut src = std::str::from_utf8(bytes)
                .map_err(|_| invalid("Mod TOML is not UTF-8"))?
                .to_owned();
            // Official MDKs use unquoted [[dependencies.${mod_id}]], not valid TOML until
            // resource processing. Substitute only a validated ID in that table name.
            for key in ["mod_id", "modid", "modId"] {
                if let Some(id) = props.get(key).filter(|s| forge_id(s)) {
                    src = src.replace(
                        &format!("[[dependencies.${{{key}}}]]"),
                        &format!("[[dependencies.{id}]]"),
                    );
                }
            }
            let m: Value =
                toml::from_str(&src).map_err(|e| invalid(format!("Invalid {path}: {e}")))?;
            let mods = m["mods"]
                .as_array()
                .filter(|v| v.len() == 1)
                .ok_or_else(|| invalid("Choose a Forge/NeoForge module declaring one mod ID"))?;
            let id = property_value(string(&mods[0]["modId"], "modId")?, props);
            let forge = declared_fml_dep(&m, &id, "forge");
            let neo = declared_fml_dep(&m, &id, "neoforge");
            if forge && (neo || path == NEOFORGE) {
                return Err(invalid(
                    "Conflicting Forge and NeoForge descriptors/dependencies",
                ));
            }
            let loader = if neo || path == NEOFORGE {
                Loader::NeoForge
            } else {
                Loader::Forge
            };
            Ok((loader, m))
        }
        _ => Err(invalid("Unrecognised mod descriptor")),
    }
}

pub(super) fn identity(
    m: &Value,
    loader: Loader,
    props: &BTreeMap<String, String>,
) -> Result<(String, String, String)> {
    let (id, name, version, first) = match loader {
        Loader::Fabric => {
            if m["schemaVersion"].as_u64() != Some(1) {
                return Err(invalid("Unsupported Fabric descriptor schema"));
            }
            let first = super::entrypoints(m)?
                .first()
                .map(|(_, c)| *c)
                .unwrap_or("");
            (&m["id"], &m["name"], &m["version"], first)
        }
        Loader::Quilt => {
            if m["schema_version"].as_u64() != Some(1)
                || m["quilt_loader"]["group"]
                    .as_str()
                    .is_none_or(str::is_empty)
            {
                return Err(invalid("Invalid Quilt descriptor schema or group"));
            }
            let q = &m["quilt_loader"];
            let first = quilt_entrypoints(m)?.first().map(|(_, c)| *c).unwrap_or("");
            (&q["id"], &q["metadata"]["name"], &q["version"], first)
        }
        Loader::Forge | Loader::NeoForge => {
            let v = &m["mods"][0];
            (&v["modId"], &v["displayName"], &v["version"], "")
        }
    };
    let id = property_value(string(id, "mod ID")?, props);
    if !id_ok(loader, &id) {
        return Err(invalid(format!(
            "Invalid or unresolved {} mod ID",
            loader.modrinth_id()
        )));
    }
    string(version, "mod version")?;
    Ok((
        id.clone(),
        property_value(name.as_str().unwrap_or(&id), props),
        first.into(),
    ))
}

fn quilt_entrypoints(m: &Value) -> Result<Vec<(&str, &str)>> {
    let mut out = Vec::new();
    if let Some(raw) = m["quilt_loader"].get("entrypoints") {
        for v in raw
            .as_object()
            .ok_or_else(|| invalid("Invalid Quilt entrypoints"))?
            .values()
        {
            for x in v
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or(std::slice::from_ref(v))
            {
                out.push(if let Some(s) = x.as_str() {
                    ("default", s)
                } else {
                    (
                        x.get("adapter")
                            .and_then(Value::as_str)
                            .unwrap_or("default"),
                        string(&x["value"], "Quilt entrypoint value")?,
                    )
                });
            }
        }
    }
    Ok(out)
}

/// Quilt ranges may be strings, OR arrays, or explicit any/all predicates. Unknown forms do not
/// prove compatibility. Independent required rows constrain the version simultaneously.
fn quilt_range(v: &Value, version: &str) -> bool {
    if let Some(s) = v.as_str() {
        return range(Loader::Quilt, s, version);
    }
    if let Some(a) = v.as_array() {
        return !a.is_empty() && a.iter().any(|x| quilt_range(x, version));
    }
    if let Some(a) = v.get("any").and_then(Value::as_array) {
        return !a.is_empty() && a.iter().any(|x| quilt_range(x, version));
    }
    if let Some(a) = v.get("all").and_then(Value::as_array) {
        return !a.is_empty() && a.iter().all(|x| quilt_range(x, version));
    }
    false
}
fn range(loader: Loader, s: &str, installed: &str) -> bool {
    if matches!(loader, Loader::Quilt | Loader::Fabric)
        && (s == installed || s.strip_prefix('=') == Some(installed))
    {
        return true;
    }
    if matches!(loader, Loader::Forge | Loader::NeoForge)
        && s.strip_prefix('[').and_then(|s| s.strip_suffix(']')) == Some(installed)
    {
        return true;
    }
    !s.contains("${") && satisfies(loader, &[s.into()], installed) == Some(true)
}
/// None = no hard requirement on this component; Some(false) also covers malformed constraints.
fn permits(m: &Value, loader: Loader, id: &str, dependency: &str, version: &str) -> Option<bool> {
    match loader {
        Loader::Fabric => {
            let v = m.get("depends")?.get(dependency)?;
            Some(if let Some(s) = v.as_str() {
                range(loader, s, version)
            } else if let Some(a) = v.as_array() {
                !a.is_empty()
                    && a.iter().all(Value::is_string)
                    && a.iter()
                        .any(|x| range(loader, x.as_str().unwrap(), version))
            } else {
                false
            })
        }
        Loader::Quilt => {
            let rows = m["quilt_loader"].get("depends")?;
            let Some(a) = rows.as_array() else {
                return Some(false);
            };
            let mut seen = false;
            for v in a {
                if v.as_str()
                    .or_else(|| v["id"].as_str())
                    .is_some_and(|id| id.rsplit(':').next() == Some(dependency))
                    && v["optional"] != true
                    && v.get("unless").is_none()
                {
                    seen = true;
                    if v.get("versions").is_some_and(|p| !quilt_range(p, version)) {
                        return Some(false);
                    }
                }
            }
            seen.then_some(true)
        }
        Loader::Forge | Loader::NeoForge => {
            let mut seen = false;
            for v in row(m, id)? {
                if v["modId"] == dependency && required_fml(v) {
                    seen = true;
                    if !v["versionRange"]
                        .as_str()
                        .is_some_and(|s| range(loader, s, version))
                    {
                        return Some(false);
                    }
                }
            }
            seen.then_some(true)
        }
    }
}
pub(super) fn loader_dependency(loader: Loader) -> &'static str {
    match loader {
        Loader::Fabric => "fabricloader",
        Loader::Quilt => "quilt_loader",
        Loader::Forge => "forge",
        Loader::NeoForge => "neoforge",
    }
}
pub(super) fn loader_match(m: &Value, loader: Loader, id: &str, version: &str) -> Option<bool> {
    permits(m, loader, id, loader_dependency(loader), version)
}

pub(super) fn for_target(
    loader: Loader,
    id: &str,
    name: &str,
    release: (&str, &Value),
    entry: &str,
    mc: &str,
    lv: &str,
) -> Result<Value> {
    let (version, license) = release;
    if !id_ok(loader, id) {
        return Err(invalid(format!(
            "The mod ID {id} is not valid for {}",
            loader.modrinth_id()
        )));
    }
    if !valid_target(mc) || !version_token(lv) {
        return Err(invalid("Invalid Minecraft or loader version"));
    }
    let m = match loader {
        Loader::Fabric => {
            let license = if license.is_string()
                || license
                    .as_array()
                    .is_some_and(|a| a.iter().all(Value::is_string))
            {
                license.clone()
            } else {
                Value::String(license.to_string())
            };
            json!({"schemaVersion":1,"id":id,"version":version,"name":name,"environment":"*","license":license,"entrypoints":{"main":[entry]},"depends":{"minecraft":mc,"fabricloader":format!(">={lv}")}})
        }
        Loader::Quilt => {
            json!({"schema_version":1,"quilt_loader":{"group":"workshop","id":id,"version":version,"metadata":{"name":name,"license":license},"intermediate_mappings":"net.fabricmc:intermediary","entrypoints":{"pre_launch":entry},"depends":[{"id":"minecraft","versions":mc},{"id":"quilt_loader","versions":format!(">={lv}")}]}})
        }
        Loader::Forge | Loader::NeoForge => {
            let mut deps = vec![];
            for (key, wanted) in [
                ("minecraft", format!("[{mc}]")),
                (loader_dependency(loader), format!("[{lv},)")),
            ] {
                let mut row =
                    json!({"modId":key,"versionRange":wanted,"ordering":"NONE","side":"BOTH"});
                if loader == Loader::NeoForge {
                    row["type"] = "required".into();
                } else {
                    row["mandatory"] = true.into();
                }
                deps.push(row);
            }
            // FML accepts one text license field; retain the complete original declaration,
            // including arrays/compound Quilt licenses, rather than granting a different license.
            let license = license
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| license.to_string());
            let mut m = json!({"license":license,"mods":[{"modId":id,"version":version,"displayName":name}],"dependencies":{(id):deps}});
            if loader == Loader::Forge || mc.starts_with("1.") {
                m["modLoader"] = "javafml".into();
                m["loaderVersion"] = "[1,)".into();
            }
            m
        }
    };
    Ok(m)
}
/// Fabric and Quilt can both consume these resources. Translate the declarations as well
/// as copying the files; identical bytes alone don't register a mixin or access widener.
pub(super) fn carry_resources(
    from: Loader,
    to: Loader,
    source: &Value,
    target: &mut Value,
) -> Result<()> {
    if !matches!(
        (from, to),
        (Loader::Fabric, Loader::Quilt) | (Loader::Quilt, Loader::Fabric)
    ) {
        return Ok(());
    }
    let side = |s: &str| match (to, s) {
        (Loader::Fabric, "dedicated_server") => "server".to_owned(),
        (Loader::Quilt, "server") => "dedicated_server".to_owned(),
        _ => s.to_owned(),
    };
    let (old_key, new_key) = if from == Loader::Fabric {
        ("mixins", "mixin")
    } else {
        ("mixin", "mixins")
    };
    if let Some(old) = source.get(old_key) {
        let mut mixins = old.as_array().cloned().unwrap_or_else(|| vec![old.clone()]);
        for mixin in &mut mixins {
            if let Some(env) = mixin.get("environment").and_then(Value::as_str) {
                mixin["environment"] = side(env).into();
            }
        }
        target[new_key] = mixins.into();
    }
    if from == Loader::Fabric {
        if let Some(env) = source["environment"].as_str() {
            target["minecraft"] = json!({"environment":side(env)});
        }
        if let Some(v) = source.get("accessWidener") {
            target["access_widener"] = v.clone();
        }
        if let Some(jars) = source.get("jars") {
            target["quilt_loader"]["jars"] = jars
                .as_array()
                .ok_or_else(|| invalid("Invalid nested JAR list"))?
                .iter()
                .map(|v| {
                    Ok(Value::String(
                        string(&v["file"], "nested JAR filename")?.into(),
                    ))
                })
                .collect::<Result<Vec<_>>>()?
                .into();
        }
    } else {
        if let Some(env) = source["minecraft"]["environment"].as_str() {
            target["environment"] = side(env).into();
        }
        if let Some(v) = source.get("access_widener") {
            let files = v
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or(std::slice::from_ref(v));
            match files {
                [] => {}
                [path] => {
                    target["accessWidener"] =
                        Value::String(string(path, "access widener filename")?.into())
                }
                _ => {
                    return Err(invalid(
                        "Fabric requires one access widener: merge the source declarations before porting this Quilt mod",
                    ));
                }
            }
        }
        if let Some(jars) = source["quilt_loader"].get("jars") {
            target["jars"] = jars
                .as_array()
                .ok_or_else(|| invalid("Invalid nested JAR list"))?
                .iter()
                .map(|v| Ok(json!({"file":string(v,"nested JAR filename")?})))
                .collect::<Result<Vec<_>>>()?
                .into();
        }
    }
    Ok(())
}
pub(super) fn encode(loader: Loader, value: &Value) -> Result<String> {
    if matches!(loader, Loader::Forge | Loader::NeoForge) {
        toml::to_string_pretty(value)
            .map_err(|e| invalid(format!("Cannot encode mod descriptor: {e}")))
    } else {
        Ok(serde_json::to_string_pretty(value)?)
    }
}

pub(super) fn retarget_values(
    m: &mut Value,
    loader: Loader,
    id: &str,
    mc: &str,
    lv: Option<&str>,
) -> Result<()> {
    if !valid_target(mc) || lv.is_some_and(|v| !version_token(v)) {
        return Err(invalid("Invalid target version"));
    }
    let mut wanted = vec![("minecraft", mc)];
    if let Some(v) = lv {
        wanted.push((loader_dependency(loader), v));
    }
    match loader {
        Loader::Fabric => {
            let deps = m
                .as_object_mut()
                .ok_or_else(|| invalid("Invalid Fabric metadata"))?
                .entry("depends")
                .or_insert_with(|| json!({}))
                .as_object_mut()
                .ok_or_else(|| invalid("Invalid Fabric dependencies"))?;
            for (key, v) in wanted {
                deps.insert(key.into(), Value::String(v.into()));
            }
        }
        Loader::Quilt => {
            let deps = m["quilt_loader"]
                .as_object_mut()
                .ok_or_else(|| invalid("Invalid Quilt metadata"))?
                .entry("depends")
                .or_insert_with(|| json!([]))
                .as_array_mut()
                .ok_or_else(|| invalid("Invalid Quilt dependencies"))?;
            for (key, v) in wanted {
                deps.retain(|r| {
                    r.as_str()
                        .or_else(|| r["id"].as_str())
                        .is_none_or(|id| id.rsplit(':').next() != Some(key))
                });
                deps.push(json!({"id":key,"versions":v}));
            }
        }
        Loader::Forge | Loader::NeoForge => {
            let obj = m
                .as_object_mut()
                .ok_or_else(|| invalid("Invalid TOML metadata"))?;
            if loader == Loader::Forge || mc.starts_with("1.") {
                obj.entry("modLoader").or_insert_with(|| "javafml".into());
                obj.entry("loaderVersion").or_insert_with(|| "[1,)".into());
            }
            let deps = obj
                .entry("dependencies")
                .or_insert_with(|| json!({}))
                .as_object_mut()
                .ok_or_else(|| invalid("Invalid TOML dependencies"))?
                .entry(id)
                .or_insert_with(|| json!([]))
                .as_array_mut()
                .ok_or_else(|| invalid("Invalid mod dependencies"))?;
            for (key, v) in wanted {
                let mut any = false;
                for r in deps
                    .iter_mut()
                    .filter(|r| r["modId"] == key && required_fml(r))
                {
                    r["versionRange"] = format!("[{v}]").into();
                    any = true;
                }
                if !any {
                    let mut r = json!({"modId":key,"versionRange":format!("[{v}]"),"ordering":"NONE","side":"BOTH"});
                    if loader == Loader::NeoForge {
                        r["type"] = "required".into()
                    } else {
                        r["mandatory"] = true.into()
                    };
                    deps.push(r);
                }
            }
        }
    }
    Ok(())
}
pub(super) fn version_license(
    m: &Value,
    loader: Loader,
    props: &BTreeMap<String, String>,
    manifest: Option<&str>,
) -> Result<(String, Value)> {
    let (v, l) = match loader {
        Loader::Fabric => (&m["version"], &m["license"]),
        Loader::Quilt => (
            &m["quilt_loader"]["version"],
            &m["quilt_loader"]["metadata"]["license"],
        ),
        _ => (&m["mods"][0]["version"], &m["license"]),
    };
    let raw = string(v, "source mod version")?;
    let version = if raw == "${file.jarVersion}" {
        manifest
            .and_then(manifest_version)
            .or_else(|| props.get("mod_version").cloned())
            .unwrap_or_else(|| raw.into())
    } else {
        property_value(raw, props)
    };
    // Source projects often expand ${version} using Gradle itself. Keep that token for
    // the new build script rather than inventing a release number for an existing mod.
    let license = if let Some(s) = l.as_str() {
        Value::String(property_value(s, props))
    } else if l.is_null() {
        Value::String("NOASSERTION".into())
    } else {
        l.clone()
    };
    Ok((version, license))
}
fn manifest_attribute(manifest: &str, key: &str) -> Option<String> {
    let mut result: Option<String> = None;
    for line in manifest.lines().take_while(|line| !line.is_empty()) {
        if let Some(continued) = line.strip_prefix(' ') {
            if let Some(v) = &mut result {
                v.push_str(continued);
            }
        } else if result.is_some() {
            break;
        } else if let Some((name, value)) = line.split_once(": ")
            && name.eq_ignore_ascii_case(key)
        {
            result = Some(value.to_owned());
        }
    }
    result
}
fn manifest_version(manifest: &str) -> Option<String> {
    manifest_attribute(manifest, "Implementation-Version")
        .filter(|v| !v.trim().is_empty() && !v.contains("${"))
}
pub(super) fn annotation(loader: Loader) -> Option<&'static [u8]> {
    match loader {
        Loader::Forge => Some(b"Lnet/minecraftforge/fml/common/Mod;"),
        Loader::NeoForge => Some(b"Lnet/neoforged/fml/common/Mod;"),
        _ => None,
    }
}

pub(super) fn verify(
    entries: &BTreeMap<String, Vec<u8>>,
    id: &str,
    mc: &str,
    loader: Loader,
    loader_version: Option<&str>,
    converting: bool,
) -> Result<()> {
    let (path, bytes) = sole_descriptor(entries)?;
    let (actual, m) = parse(path, bytes, &BTreeMap::new())?;
    if actual != loader || (loader == Loader::NeoForge && path != native_path(loader, mc)) {
        return Err(invalid(format!(
            "This JAR is not a native {} mod for Minecraft {mc}",
            loader.modrinth_id()
        )));
    }
    let (actual_id, _, _) = identity(&m, actual, &BTreeMap::new())?;
    if actual_id != id
        || !valid_target(mc)
        || permits(&m, loader, id, "minecraft", mc) != Some(true)
    {
        return Err(invalid(format!(
            "The output mod does not match {id} for Minecraft {mc}"
        )));
    }
    if let Some(version) = loader_version
        && (!version_token(version) || loader_match(&m, loader, id, version) != Some(true))
    {
        return Err(invalid(format!(
            "The output mod does not declare compatibility with {} {version}",
            loader.modrinth_id()
        )));
    }
    let version = match loader {
        Loader::Fabric => &m["version"],
        Loader::Quilt => &m["quilt_loader"]["version"],
        _ => &m["mods"][0]["version"],
    };
    if string(version, "mod version")?.contains("${") {
        let manifest = entries
            .get("META-INF/MANIFEST.MF")
            .and_then(|v| std::str::from_utf8(v).ok());
        if !(matches!(loader, Loader::Forge | Loader::NeoForge)
            && version == "${file.jarVersion}"
            && manifest.and_then(manifest_version).is_some())
        {
            return Err(invalid("Build left the mod version unexpanded"));
        }
    }
    if converting && matches!(loader, Loader::Fabric | Loader::Quilt) {
        verify_port_entrypoints(entries, &m, loader)?;
    }
    match loader {
        Loader::Fabric => super::verify_json_resources(entries, &m),
        Loader::Quilt => {
            let q = &m["quilt_loader"];
            let ep = quilt_entrypoints(&m)?
                .into_iter()
                .map(|(adapter, value)| json!({"adapter":adapter,"value":value}))
                .collect::<Vec<_>>();
            let mut common = json!({"entrypoints":{"all":ep}});
            if let Some(v) = q.get("language_adapters") {
                common["languageAdapters"] = v.clone();
            }
            if let Some(v) = m.get("mixin") {
                common["mixins"] =
                    Value::Array(v.as_array().cloned().unwrap_or_else(|| vec![v.clone()]));
            }
            if let Some(v) = m.get("access_widener") {
                // Quilt allows more than one widener.
                for path in v
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or(std::slice::from_ref(v))
                {
                    super::verify_json_resources(entries, &json!({"accessWidener":path}))?;
                }
            }
            if let Some(v) = q.get("jars") {
                common["jars"] = Value::Array(
                    v.as_array()
                        .ok_or_else(|| invalid("Invalid Quilt nested JARs"))?
                        .iter()
                        .map(|name| json!({"file":name}))
                        .collect(),
                );
            }
            super::verify_json_resources(entries, &common)
        }
        Loader::Forge | Loader::NeoForge => {
            string(&m["license"], "mod license")?;
            if loader == Loader::Forge || mc.starts_with("1.") {
                string(&m["modLoader"], "FML language provider")?;
                string(&m["loaderVersion"], "FML language version range")?;
            }
            let data_only = m["modLoader"] == "lowcodefml"
                && (!converting
                    || !entries.keys().any(|n| n.ends_with(".class"))
                    || m["mixins"].as_array().is_some_and(|a| !a.is_empty()));
            if !data_only && !has_mod_class(entries, loader, id) {
                return Err(invalid(format!(
                    "No compiled @Mod(\"{id}\") entrypoint for {}",
                    loader.modrinth_id()
                )));
            }
            if let Some(configs) = m.get("mixins") {
                super::verify_json_resources(entries, &json!({"mixins":configs}))?;
            }
            if let Some(raw) = entries
                .get("META-INF/MANIFEST.MF")
                .and_then(|v| std::str::from_utf8(v).ok())
            {
                if let Some(configs) = manifest_attribute(raw, "MixinConfigs") {
                    let configs: Vec<_> = configs
                        .split(',')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .collect();
                    super::verify_json_resources(entries, &json!({"mixins":configs}))?;
                }
            }
            if let Some(raw) = entries.get("META-INF/jarjar/metadata.json") {
                if raw.len() > super::MAX_FILE_BYTES {
                    return Err(invalid("Jar-in-jar metadata is too large"));
                }
                let nested: Value = serde_json::from_slice(raw)?;
                let jars = nested["jars"]
                    .as_array()
                    .ok_or_else(|| invalid("Invalid Jar-in-jar metadata"))?
                    .iter()
                    .map(|j| Ok(json!({"file":string(&j["path"],"embedded JAR path")?})))
                    .collect::<Result<Vec<_>>>()?;
                super::verify_json_resources(entries, &json!({"jars":jars}))?;
            }
            Ok(())
        }
    }
}
// A class-based Fabric initializer does not become a Quilt initializer when a descriptor is
// renamed. On ports, follow the local type hierarchy to verify the interface requested by the
// default adapter. Other adapter kinds and method references retain their structural checks.
fn verify_port_entrypoints(
    entries: &BTreeMap<String, Vec<u8>>,
    m: &Value,
    loader: Loader,
) -> Result<()> {
    let metadata = if loader == Loader::Quilt {
        &m["quilt_loader"]
    } else {
        m
    };
    let groups: &[(&str, &str)] = if loader == Loader::Quilt {
        &[
            (
                "pre_launch",
                "org/quiltmc/loader/api/entrypoint/PreLaunchEntrypoint",
            ),
            ("init", "org/quiltmc/qsl/base/api/entrypoint/ModInitializer"),
            (
                "client_init",
                "org/quiltmc/qsl/base/api/entrypoint/client/ClientModInitializer",
            ),
            (
                "server_init",
                "org/quiltmc/qsl/base/api/entrypoint/server/DedicatedServerModInitializer",
            ),
        ]
    } else {
        &[
            ("main", "net/fabricmc/api/ModInitializer"),
            ("client", "net/fabricmc/api/ClientModInitializer"),
            ("server", "net/fabricmc/api/DedicatedServerModInitializer"),
            (
                "preLaunch",
                "net/fabricmc/loader/api/entrypoint/PreLaunchEntrypoint",
            ),
        ]
    };
    let mut remaining = super::MAX_PROJECT_BYTES * 2;
    let mut verified = std::collections::BTreeSet::new();
    for &(key, interface) in groups {
        let Some(group) = metadata["entrypoints"].get(key) else {
            continue;
        };
        for value in group
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or(std::slice::from_ref(group))
        {
            if value
                .get("adapter")
                .and_then(Value::as_str)
                .is_some_and(|s| s != "default")
            {
                continue;
            }
            let Some(class) = value
                .as_str()
                .or_else(|| value["value"].as_str())
                .filter(|s| !s.contains("::"))
            else {
                continue;
            };
            if !verified.insert((class, interface)) {
                continue;
            }
            let mut pending = vec![format!("{}.class", class.replace('.', "/"))];
            let mut visited = std::collections::BTreeSet::new();
            let mut found = false;
            while !found && let Some(path) = pending.pop() {
                let Some(bytes) = entries.get(&path) else {
                    continue;
                };
                remaining = remaining.checked_sub(bytes.len()).ok_or_else(|| {
                    invalid("Entrypoint type hierarchy exceeds verification budget")
                })?;
                if !super::inspect_class(bytes, &path, None, |raw| {
                    if raw == interface.as_bytes() {
                        found = true;
                    } else if raw.len() < 512
                        && let Ok(name) = std::str::from_utf8(raw)
                    {
                        let key = format!("{name}.class");
                        if let Some((name, _)) = entries.get_key_value(&key)
                            && visited.insert(name)
                        {
                            pending.push(key);
                        }
                    }
                }) {
                    return Err(invalid(format!("Invalid entrypoint class {path}")));
                }
            }
            if !found {
                return Err(invalid(format!(
                    "Ported entrypoint {class} must implement {} for {key}; update its Java sources, not just the descriptor",
                    interface.replace('/', ".")
                )));
            }
        }
    }
    Ok(())
}
pub(super) fn sole_descriptor(entries: &BTreeMap<String, Vec<u8>>) -> Result<(&str, &Vec<u8>)> {
    let mut all = entries.iter().filter(|(n, _)| known(n));
    let (path, data) = all
        .next()
        .ok_or_else(|| invalid("No supported Fabric, Quilt, Forge or NeoForge mod descriptor"))?;
    if all.next().is_some() {
        return Err(invalid(
            "JAR contains multiple loader descriptors; choose a single-loader source module",
        ));
    }
    Ok((path, data))
}
pub(super) fn mod_class<'a>(
    entries: &'a BTreeMap<String, Vec<u8>>,
    loader: Loader,
    id: &str,
) -> Option<&'a str> {
    let annotation = annotation(loader)?;
    entries
        .iter()
        .filter(|(n, v)| {
            n.ends_with(".class") && v.windows(annotation.len()).any(|w| w == annotation)
        })
        .find(|(n, v)| super::class_matches_mod(v, n, Some((annotation, id.as_bytes()))))
        .map(|(n, _)| n.as_str())
}
fn has_mod_class(entries: &BTreeMap<String, Vec<u8>>, loader: Loader, id: &str) -> bool {
    mod_class(entries, loader, id).is_some()
}
