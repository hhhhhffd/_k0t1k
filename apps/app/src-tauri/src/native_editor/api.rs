#[path = "annotations.rs"]
mod annotations;

use std::{
    io::{self, BufRead, Cursor, Read, Write},
    path::{Path, PathBuf},
};

use base64::{Engine, engine::general_purpose::STANDARD};
use image::{ImageFormat, RgbaImage, imageops::FilterType};
use serde::Deserialize;
use serde_json::{Value, json};
use tauri::State;

use super::{
    load_image,
    render::{self, Crop, Mark, Tool},
    save_image,
};
use crate::{
    error::{AppError, CommandResult},
    media::{self, MediaSource},
    state::AppState,
};

const MAX_REQUEST: usize = 1024 * 1024;
const MAX_MARKS: usize = 128;
const MAX_POINTS: usize = 8192;

#[derive(Deserialize)]
pub struct EditDocument {
    crop: Crop,
    marks: Vec<Mark>,
}

impl EditDocument {
    fn validate(&self, image: &RgbaImage) -> Result<(), String> {
        self.validate_dimensions(image.width(), image.height())
    }

    fn validate_dimensions(&self, width: u32, height: u32) -> Result<(), String> {
        let c = self.crop;
        if c.width == 0
            || c.height == 0
            || c.x.checked_add(c.width).is_none_or(|x| x > width)
            || c.y.checked_add(c.height).is_none_or(|y| y > height)
        {
            return Err("Invalid crop".into());
        }
        if self.marks.len() > MAX_MARKS {
            return Err("Too many marks".into());
        }
        let mut points = 0usize;
        for mark in &self.marks {
            points = points.saturating_add(mark.points.len());
            if mark.points.is_empty()
                || points > MAX_POINTS
                || mark.text.len() > 4096
                || !mark.width.is_finite()
                || !(1.0..=64.0).contains(&mark.width)
                || mark
                    .font_size
                    .is_some_and(|size| !size.is_finite() || !(8.0..=256.0).contains(&size))
                || mark
                    .blur_radius
                    .is_some_and(|radius| !radius.is_finite() || !(1.0..=40.0).contains(&radius))
                || mark.step > 10000
                || mark.points.iter().any(|p| {
                    !p.x.is_finite()
                        || !p.y.is_finite()
                        || p.x < 0.0
                        || p.y < 0.0
                        || p.x > width as f32
                        || p.y > height as f32
                })
            {
                return Err("Invalid mark".into());
            }
        }
        Ok(())
    }
}

fn edited(image: &RgbaImage, edit: &EditDocument) -> Result<RgbaImage, String> {
    edit.validate(image)?;
    let needs_font = edit
        .marks
        .iter()
        .any(|mark| matches!(mark.tool, Tool::Text | Tool::Step));
    let font = if needs_font {
        let bytes = std::env::var_os("WINDIR")
            .and_then(|dir| std::fs::read(PathBuf::from(dir).join("Fonts").join("arial.ttf")).ok())
            .ok_or("Text font unavailable")?;
        Some(ab_glyph::FontArc::try_from_vec(bytes).map_err(|_| "Text font unavailable")?)
    } else {
        None
    };
    Ok(render::render(image, edit.crop, &edit.marks, font.as_ref()))
}

fn preview(
    image: &RgbaImage,
    edit: &EditDocument,
    full_resolution: bool,
) -> Result<Vec<u8>, String> {
    let image = edited(image, edit)?;
    let image = if !full_resolution && image.width().max(image.height()) > 1600 {
        image::imageops::resize(
            &image,
            ((u64::from(image.width()) * 1600 / u64::from(image.width().max(image.height())))
                as u32)
                .max(1),
            ((u64::from(image.height()) * 1600 / u64::from(image.width().max(image.height())))
                as u32)
                .max(1),
            FilterType::Triangle,
        )
    } else {
        image
    };
    let mut bytes = Cursor::new(Vec::new());
    image
        .write_to(&mut bytes, ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    Ok(bytes.into_inner())
}

fn save(path: &Path, image: &RgbaImage, edit: &EditDocument) -> Result<String, String> {
    let path = save_image(path, &edited(image, edit)?)?;
    path.file_name()
        .and_then(|name| name.to_str())
        .map(str::to_owned)
        .ok_or_else(|| "Invalid output filename".into())
}

async fn resolve(
    state: &AppState,
    source: MediaSource,
    instance_id: Option<String>,
    file_name: String,
) -> CommandResult<PathBuf> {
    if !matches!(
        source,
        MediaSource::Screenshots | MediaSource::SharedScreenshots
    ) {
        return Err(AppError::new("only screenshots can be edited"));
    }
    media::media_path(state, source, instance_id, file_name).await
}

async fn work<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> CommandResult<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(AppError::from)?
        .map_err(AppError::new)
}

#[tauri::command]
pub async fn load_screenshot_annotations(
    state: State<'_, AppState>,
    source: MediaSource,
    instance_id: Option<String>,
    file_name: String,
) -> CommandResult<Value> {
    let path = resolve(&state, source, instance_id, file_name).await?;
    let root = state.location.root.clone();
    work(move || {
        annotations::load(&root, &path).map(|(revision, stored)| {
            json!({"sourceRevision": revision, "saved": stored.map(|s| json!({"edit": s.edit, "editedAt": s.edited_at}))})
        })
    })
    .await
}

#[tauri::command]
pub async fn save_screenshot_annotations(
    state: State<'_, AppState>,
    source: MediaSource,
    instance_id: Option<String>,
    file_name: String,
    source_revision: String,
    edit: Value,
) -> CommandResult<u64> {
    let path = resolve(&state, source, instance_id, file_name).await?;
    let root = state.location.root.clone();
    work(move || annotations::save(&root, &path, &source_revision, edit)).await
}

#[tauri::command]
pub async fn preview_screenshot_edit(
    state: State<'_, AppState>,
    source: MediaSource,
    instance_id: Option<String>,
    file_name: String,
    edit: EditDocument,
    full_resolution: Option<bool>,
) -> CommandResult<tauri::ipc::Response> {
    let path = resolve(&state, source, instance_id, file_name).await?;
    let bytes =
        work(move || preview(&load_image(&path)?, &edit, full_resolution.unwrap_or(false))).await?;
    Ok(tauri::ipc::Response::new(bytes))
}

#[tauri::command]
pub async fn save_screenshot_edit(
    state: State<'_, AppState>,
    source: MediaSource,
    instance_id: Option<String>,
    file_name: String,
    edit: EditDocument,
) -> CommandResult<String> {
    let path = resolve(&state, source, instance_id, file_name).await?;
    work(move || save(&path, &load_image(&path)?, &edit)).await
}

#[tauri::command]
pub async fn copy_screenshot_edit(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    source: MediaSource,
    instance_id: Option<String>,
    file_name: String,
    edit: EditDocument,
) -> CommandResult<()> {
    let path = resolve(&state, source, instance_id, file_name).await?;
    let image = work(move || edited(&load_image(&path)?, &edit)).await?;
    let (tx, rx) = tokio::sync::oneshot::channel();
    let owner = window.clone();
    window.run_on_main_thread(move || {
        let result = owner.hwnd().map_err(|e| e.to_string()).and_then(|hwnd| {
            crate::media_windows::clipboard_image(
                hwnd.0 as _,
                image.as_raw(),
                image.width(),
                image.height(),
            )
        });
        let _ = tx.send(result);
    })?;
    rx.await
        .map_err(|_| AppError::new("native image clipboard failed"))?
        .map_err(AppError::new)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Request {
    op: String,
    edit: Option<EditDocument>,
    full_resolution: Option<bool>,
}

fn response(path: &Path, image: &RgbaImage, request: Request) -> Result<Value, String> {
    match request.op.as_str() {
        "info" => Ok(json!({"ok": true, "width": image.width(), "height": image.height()})),
        "preview" => Ok(
            json!({"ok": true, "pngBase64": STANDARD.encode(preview(image, &request.edit.ok_or("Missing edit")?, request.full_resolution.unwrap_or(false))?)}),
        ),
        "save" => Ok(
            json!({"ok": true, "fileName": save(path, image, &request.edit.ok_or("Missing edit")?)?}),
        ),
        _ => Err("Unknown operation".into()),
    }
}

fn serve<R: BufRead, W: Write>(
    path: &Path,
    image: &RgbaImage,
    mut input: R,
    mut output: W,
) -> Result<(), String> {
    loop {
        let mut line = Vec::new();
        let count = (&mut input)
            .take((MAX_REQUEST + 1) as u64)
            .read_until(b'\n', &mut line)
            .map_err(|e| e.to_string())?;
        if count == 0 {
            return Ok(());
        }
        let too_long = count > MAX_REQUEST;
        let result = if too_long {
            Err("Request too large".into())
        } else {
            serde_json::from_slice::<Request>(&line)
                .map_err(|e| format!("Invalid request: {e}"))
                .and_then(|request| response(path, image, request))
        };
        let value = result.unwrap_or_else(|error| json!({"ok": false, "error": error}));
        serde_json::to_writer(&mut output, &value).map_err(|e| e.to_string())?;
        output
            .write_all(b"\n")
            .and_then(|_| output.flush())
            .map_err(|e| e.to_string())?;
        if too_long {
            return Ok(());
        }
    }
}

pub fn serve_stdio(path: PathBuf) -> Result<(), String> {
    let image = load_image(&path)?;
    serve(&path, &image, io::stdin().lock(), io::stdout().lock())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_invalid_documents() {
        let image = RgbaImage::new(10, 10);
        for doc in [
            r#"{"crop":{"x":9,"y":0,"width":2,"height":1},"marks":[]}"#,
            r#"{"crop":{"x":0,"y":0,"width":10,"height":10},"marks":[{"tool":"pen","points":[{"x":11,"y":0}],"color":[0,0,0,255],"width":1,"text":"","step":0}]}"#,
        ] {
            let doc: EditDocument = serde_json::from_str(doc).unwrap();
            assert!(doc.validate(&image).is_err());
        }
    }
    #[test]
    fn validates_optional_sizes_and_legacy_documents() {
        let image = RgbaImage::new(10, 10);
        let base = json!({"crop":{"x":0,"y":0,"width":10,"height":10}, "marks":[{
            "tool":"text", "points":[{"x":1,"y":1}], "color":[0,0,0,255],
            "width":1, "text":"test", "step":0
        }]});
        let validate = |doc: Value| {
            serde_json::from_value::<EditDocument>(doc)
                .unwrap()
                .validate(&image)
        };
        assert!(validate(base.clone()).is_ok());
        for (field, value, valid) in [
            ("fontSize", 8.0, true),
            ("fontSize", 256.0, true),
            ("fontSize", 7.0, false),
            ("fontSize", 257.0, false),
            ("blurRadius", 1.0, true),
            ("blurRadius", 40.0, true),
            ("blurRadius", 0.0, false),
            ("blurRadius", 41.0, false),
        ] {
            let mut doc = base.clone();
            doc["marks"][0][field] = json!(value);
            assert_eq!(validate(doc).is_ok(), valid, "{field}: {value}");
        }
        let mut doc: EditDocument = serde_json::from_value(base).unwrap();
        doc.marks[0].font_size = Some(f32::NAN);
        assert!(doc.validate(&image).is_err());
        doc.marks[0].font_size = None;
        doc.marks[0].blur_radius = Some(f32::INFINITY);
        assert!(doc.validate(&image).is_err());
    }

    #[test]
    fn preview_resolution_is_optional_and_preserves_crop_pixels() {
        let image = RgbaImage::from_pixel(2000, 4, image::Rgba([1, 2, 3, 255]));
        let edit: EditDocument = serde_json::from_value(json!({
            "crop":{"x":0,"y":0,"width":2000,"height":4}, "marks":[]
        }))
        .unwrap();
        let small = image::load_from_memory(&preview(&image, &edit, false).unwrap()).unwrap();
        let full = image::load_from_memory(&preview(&image, &edit, true).unwrap()).unwrap();
        assert_eq!((small.width(), small.height()), (1600, 3));
        assert_eq!((full.width(), full.height()), (2000, 4));
        assert_eq!(full.to_rgba8(), image);
        let request: Request =
            serde_json::from_value(json!({"op":"preview","fullResolution":true})).unwrap();
        assert_eq!(request.full_resolution, Some(true));
    }

    #[test]
    fn stdio_writes_one_json_per_request() {
        let image = RgbaImage::new(2, 3);
        let mut out = Vec::new();
        serve(
            Path::new("unused.png"),
            &image,
            &b"{\"op\":\"info\"}\n{\"op\":\"bad\"}\n"[..],
            &mut out,
        )
        .unwrap();
        let lines: Vec<Value> = std::str::from_utf8(&out)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0], json!({"ok":true,"width":2,"height":3}));
        assert_eq!(lines[1]["ok"], false);
    }
}
