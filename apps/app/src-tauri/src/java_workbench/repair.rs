use std::collections::{BTreeMap, BTreeSet};

use k0t1k_core::java_workshop::{SourcePreview, SourceSet};

fn identifier(s: &str) -> bool {
    let mut chars = s.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || matches!(c, '_' | '$'))
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '$'))
}

fn trivia(mut s: &str) -> Option<&str> {
    loop {
        s = s.trim_start();
        if let Some(comment) = s.strip_prefix("//") {
            s = comment.split_once('\n').map_or("", |(_, rest)| rest);
        } else if let Some(comment) = s.strip_prefix("/*") {
            s = comment.split_once("*/")?.1;
        } else {
            return Some(s);
        }
    }
}

struct Header<'a> {
    package: Option<&'a str>,
    imports: BTreeSet<&'a str>,
    insert_at: usize,
}

// Read just the package and leading import declarations. Unusual syntax is left to the model;
// never interpret comments, string literals, wildcard imports or class bodies as type evidence.
fn header(src: &str) -> Option<Header<'_>> {
    let mut rest = src.strip_prefix('\u{feff}').unwrap_or(src);
    let mut h = Header {
        package: None,
        imports: BTreeSet::new(),
        insert_at: src.len() - rest.len(),
    };
    let mut saw_import = false;
    loop {
        rest = trivia(rest)?;
        let (keyword, body) = if let Some(s) = rest.strip_prefix("package") {
            ("package", s)
        } else if let Some(s) = rest.strip_prefix("import") {
            ("import", s)
        } else {
            break;
        };
        if !body.starts_with(char::is_whitespace) {
            break;
        }
        let (decl, tail) = body.split_once(';')?;
        let name = decl.trim();
        if keyword == "package" {
            if saw_import || h.package.is_some() || !name.split('.').all(identifier) {
                return None;
            }
            h.package = Some(name);
            h.insert_at = src.len() - tail.len();
        } else {
            if !saw_import {
                h.insert_at = src.len() - rest.len();
                saw_import = true;
            }
            if name.contains('.') && name.split('.').all(identifier) {
                h.imports.insert(name);
            }
        }
        rest = tail;
    }
    Some(h)
}

/// Repair only a type javac actually reported missing in a changed compilation unit. The import
/// must come from that same unit in the reviewed snapshot, not a hardcoded API or a catalog guess.
/// These are still candidate edits: they must compile and go through normal diff review.
pub(super) fn removed_imports(
    reviewed: &SourceSet,
    candidate: &SourceSet,
    log: &str,
) -> Vec<SourcePreview> {
    let lines: Vec<_> = log.lines().collect();
    let mut by_path: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for (index, line) in lines.iter().enumerate() {
        let Some(location) = line.trim().strip_suffix(": error: cannot find symbol") else {
            continue;
        };
        let Some((path, line_no)) = location.rsplit_once(':') else {
            continue;
        };
        let path = path.strip_prefix("/work/").unwrap_or(path);
        if !path.ends_with(".java") {
            continue;
        }
        let Some(source) = candidate.content(path) else {
            continue;
        };
        let Some(n) = line_no.parse::<usize>().ok().and_then(|n| n.checked_sub(1)) else {
            continue;
        };
        let Some(at_error) = source.lines().nth(n) else {
            continue;
        };
        let symbol = lines[index + 1..]
            .iter()
            .take(5)
            .take_while(|l| !l.contains(": error:"))
            .find_map(|l| l.trim().strip_prefix("symbol:"))
            .and_then(|s| {
                let mut w = s.split_whitespace();
                matches!(w.next()?, "class" | "interface" | "enum" | "record").then_some(w.next()?)
            });
        if let Some(name) = symbol
            && identifier(name)
            && at_error
                .split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '$')))
                .any(|s| s == name)
        {
            by_path.entry(path).or_default().insert(name);
        }
    }
    by_path
        .into_iter()
        .filter_map(|(path, missing)| {
            let before = reviewed.content(path)?;
            let now = candidate.content(path)?;
            if before == now {
                return None;
            }
            let old = header(before)?;
            let new = header(now)?;
            if old.package != new.package {
                return None;
            }
            let mut add = BTreeSet::new();
            for name in missing {
                let matches = |p: &&str| p.rsplit('.').next() == Some(name);
                if new.imports.iter().any(matches) {
                    continue;
                }
                let mut previous = old.imports.iter().filter(|p| matches(p));
                if let (Some(&p), None) = (previous.next(), previous.next()) {
                    add.insert(p);
                }
            }
            if add.is_empty() {
                return None;
            }
            let nl = if now.contains("\r\n") { "\r\n" } else { "\n" };
            let mut imports = if new.insert_at != 0 && !now[..new.insert_at].ends_with('\n') {
                nl.to_owned()
            } else {
                String::new()
            };
            for p in add {
                imports.push_str("import ");
                imports.push_str(p);
                imports.push(';');
                imports.push_str(nl);
            }
            let mut content = now.to_owned();
            content.insert_str(new.insert_at, &imports);
            Some(SourcePreview {
                path: path.into(),
                content,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    const PATH: &str = "src/main/java/demo/Hook.java";
    fn files(text: &str) -> SourceSet {
        SourceSet::new(vec![SourcePreview {
            path: PATH.into(),
            content: text.into(),
        }])
        .unwrap()
    }
    const ERROR: &str = "/work/src/main/java/demo/Hook.java:3: error: cannot find symbol\nclass Hook implements Listener {}\n                      ^\n  symbol: class Listener\n1 error";
    #[test]
    fn recovers_only_an_import_removed_from_the_failing_file() {
        let reviewed = files(
            "package demo;\nimport sample.api.Listener;\nclass Hook implements Listener {}\n",
        );
        let current = files(
            "package demo;\r\nimport sample.api.Event;\r\nclass Hook implements Listener { Event event; }\r\n",
        );
        let changes = removed_imports(&reviewed, &current, ERROR);
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].path, PATH);
        assert_eq!(
            changes[0].content,
            "package demo;\r\nimport sample.api.Listener;\r\nimport sample.api.Event;\r\nclass Hook implements Listener { Event event; }\r\n"
        );
        assert!(
            !current
                .content(PATH)
                .unwrap()
                .contains("import sample.api.Listener;")
        );
        assert!(
            removed_imports(&reviewed, &current, &ERROR.replace("/work/", "/outside/")).is_empty()
        );
    }
    #[test]
    fn does_not_guess_types_or_restore_comments_or_conflicting_imports() {
        let reviewed = files(
            "package demo;\n/* import sample.api.Listener; */\nimport sample.api.*;\nclass Hook {}\n",
        );
        let current = files("package demo;\n\nclass Hook implements Listener {}\n");
        assert!(removed_imports(&reviewed, &current, ERROR).is_empty());
        let reviewed = files("package demo;\nimport sample.api.Listener;\nclass Hook {}\n");
        let occupied =
            files("package demo;\nimport other.Listener;\nclass Hook implements Listener {}\n");
        assert!(removed_imports(&reviewed, &occupied, ERROR).is_empty());
        assert!(
            removed_imports(
                &reviewed,
                &current,
                &ERROR.replace("symbol: class", "symbol: variable")
            )
            .is_empty()
        );
    }
}
