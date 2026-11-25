//! Font families installed on this computer, for the interface font picker. The webview cannot list local fonts itself.

use std::{collections::BTreeMap, sync::OnceLock};

fn system_fonts() -> &'static fontdb::Database {
    static DATABASE: OnceLock<fontdb::Database> = OnceLock::new();
    DATABASE.get_or_init(|| {
        let mut db = fontdb::Database::new();
        db.load_system_fonts();
        db
    })
}

/// Resolve an installed family and face, returning font data and its collection index.
/// Unknown families return None; callers decide their own fallback.
pub fn system_font_data(family: &str, bold: bool, italic: bool) -> Option<(Vec<u8>, u32)> {
    let db = system_fonts();
    let id = db.query(&fontdb::Query {
        families: &[fontdb::Family::Name(family)],
        weight: if bold {
            fontdb::Weight::BOLD
        } else {
            fontdb::Weight::NORMAL
        },
        style: if italic {
            fontdb::Style::Italic
        } else {
            fontdb::Style::Normal
        },
        ..Default::default()
    })?;
    db.with_face_data(id, |data, index| (data.to_vec(), index))
}

/// Sorted family names without duplicates (compared case-insensitively). Names starting with `.` are hidden system fonts.
pub fn list_system_families() -> Vec<String> {
    let db = system_fonts();
    let mut by_key = BTreeMap::new();
    for face in db.faces() {
        // the first family is the primary (English when the font has one) name
        let Some((name, _)) = face.families.first() else {
            continue;
        };
        if name.is_empty() || name.starts_with('.') {
            continue;
        }
        by_key
            .entry(name.to_lowercase())
            .or_insert_with(|| name.clone());
    }
    by_key.into_values().collect()
}
