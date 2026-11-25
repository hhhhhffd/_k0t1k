pub mod api;
mod render;
pub use api::serve_stdio;

use std::{
    fs::{self, OpenOptions},
    io::{Cursor, Read},
    path::{Path, PathBuf},
};

use eframe::egui::{
    self, Color32, ColorImage, Pos2, Rect, Sense, Stroke, StrokeKind, TextureHandle,
    TextureOptions, Vec2,
};
use image::{ImageFormat, ImageReader, RgbaImage};
use k0t1k_core::i18n::tr;
use render::{Crop, Mark, Point, Tool};

const MAX_BYTES: u64 = 32 * 1024 * 1024;
const MAX_PIXELS: u64 = 24_000_000;

pub fn run(path: PathBuf) -> Result<(), String> {
    let source = load_image(&path)?;
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1100.0, 760.0])
            .with_min_inner_size([600.0, 400.0]),
        ..Default::default()
    };
    eframe::run_native(
        tr("Screenshot editor", "Редактор скриншотов"),
        options,
        Box::new(move |_cc| Ok(Box::new(Editor::new(path, source)))),
    )
    .map_err(|error| format!("Cannot open editor: {error}"))
}

fn load_image(path: &Path) -> Result<RgbaImage, String> {
    let file = fs::File::open(path).map_err(|e| format!("Cannot open image: {e}"))?;
    if file.metadata().map_err(|e| e.to_string())?.len() > MAX_BYTES {
        return Err("Image exceeds the 32 MiB limit".into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("Cannot read image: {e}"))?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err("Image exceeds the 32 MiB limit".into());
    }
    let format = image::guess_format(&bytes).map_err(|e| format!("Invalid image: {e}"))?;
    if !matches!(format, ImageFormat::Png | ImageFormat::Jpeg) {
        return Err("Only PNG and JPEG are supported".into());
    }
    let (width, height) = ImageReader::with_format(Cursor::new(&bytes), format)
        .into_dimensions()
        .map_err(|e| format!("Invalid image: {e}"))?;
    if width == 0
        || height == 0
        || width > 8192
        || height > 8192
        || u64::from(width) * u64::from(height) > MAX_PIXELS
    {
        return Err(tr(
            "Image exceeds the editor size limit",
            "Снимок слишком большой для редактора",
        )
        .into());
    }
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(width);
    limits.max_image_height = Some(height);
    limits.max_alloc = Some(256 * 1024 * 1024);
    let mut reader = ImageReader::with_format(Cursor::new(&bytes), format);
    reader.limits(limits);
    reader
        .decode()
        .map(|image| image.to_rgba8())
        .map_err(|e| format!("Cannot decode image: {e}"))
}

fn save_image(path: &Path, image: &RgbaImage) -> Result<PathBuf, String> {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let stem: String = stem
        .chars()
        .scan(0, |size, ch| {
            *size += ch.len_utf8();
            (*size <= 210).then_some(ch)
        })
        .collect();
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    for number in 1..=10000 {
        let path = parent.join(format!("{stem}-edited-{number}.png"));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                if let Err(error) = image.write_to(&mut file, ImageFormat::Png) {
                    drop(file);
                    return match fs::remove_file(&path) {
                        Ok(()) => Err(format!("Cannot save image: {error}")),
                        Err(cleanup) => Err(format!(
                            "Cannot save image: {error}; cannot remove partial file {}: {cleanup}",
                            path.display()
                        )),
                    };
                }
                return Ok(path);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(format!("Cannot save image: {error}")),
        }
    }
    Err("No available output filename".into())
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Select,
    Crop,
    Arrow,
    Line,
    Pen,
    Rectangle,
    Ellipse,
    Text,
    Step,
    Highlight,
    Blur,
    Pixelate,
    Redact,
}
impl Mode {
    fn tool(self) -> Option<Tool> {
        Some(match self {
            Self::Select | Self::Crop => return None,
            Self::Arrow => Tool::Arrow,
            Self::Line => Tool::Line,
            Self::Pen => Tool::Pen,
            Self::Rectangle => Tool::Rectangle,
            Self::Ellipse => Tool::Ellipse,
            Self::Text => Tool::Text,
            Self::Step => Tool::Step,
            Self::Highlight => Tool::Highlight,
            Self::Blur => Tool::Blur,
            Self::Pixelate => Tool::Pixelate,
            Self::Redact => Tool::Redact,
        })
    }
}

#[derive(Clone)]
struct State {
    crop: Crop,
    marks: Vec<Mark>,
    revision: u64,
}

struct Editor {
    path: PathBuf,
    source: RgbaImage,
    state: State,
    undo: Vec<State>,
    redo: Vec<State>,
    mode: Mode,
    selected: Option<usize>,
    color: Color32,
    width: f32,
    text: String,
    draft: Vec<Point>,
    texture: Option<TextureHandle>,
    rendered: Option<RgbaImage>,
    dirty: bool,
    font: Option<ab_glyph::FontArc>,
    status: String,
    next_revision: u64,
    saved_revision: u64,
    confirm_close: bool,
    close_approved: bool,
}

impl Editor {
    fn new(path: PathBuf, source: RgbaImage) -> Self {
        let crop = Crop {
            x: 0,
            y: 0,
            width: source.width(),
            height: source.height(),
        };
        let font = std::env::var_os("WINDIR")
            .and_then(|dir| fs::read(PathBuf::from(dir).join("Fonts").join("arial.ttf")).ok())
            .and_then(|bytes| ab_glyph::FontArc::try_from_vec(bytes).ok());
        let status = if font.is_none() {
            "Text font unavailable".into()
        } else {
            String::new()
        };
        Self {
            path,
            source,
            state: State {
                crop,
                marks: Vec::new(),
                revision: 0,
            },
            undo: Vec::new(),
            redo: Vec::new(),
            mode: Mode::Arrow,
            selected: None,
            color: Color32::RED,
            width: 4.0,
            text: String::new(),
            draft: Vec::new(),
            texture: None,
            rendered: None,
            dirty: true,
            font,
            status,
            next_revision: 1,
            saved_revision: 0,
            confirm_close: false,
            close_approved: false,
        }
    }
    fn checkpoint(&mut self) {
        if self.undo.len() == 60 {
            self.undo.remove(0);
        }
        self.undo.push(self.state.clone());
        self.state.revision = self.next_revision;
        self.next_revision += 1;
        self.redo.clear();
        self.dirty = true;
    }
    fn refresh(&mut self, ctx: &egui::Context) {
        if !self.dirty {
            return;
        }
        let image = render::render(
            &self.source,
            self.state.crop,
            &self.state.marks,
            self.font.as_ref(),
        );
        let color = ColorImage::from_rgba_unmultiplied(
            [image.width() as usize, image.height() as usize],
            image.as_raw(),
        );
        self.texture = Some(ctx.load_texture("edited screenshot", color, TextureOptions::LINEAR));
        self.rendered = Some(image);
        self.dirty = false;
    }
    fn save(&mut self) -> Result<PathBuf, String> {
        let image = self.rendered.as_ref().ok_or("Image is not ready")?;
        save_image(&self.path, image)
    }
    fn finish_draft(&mut self) {
        if self.draft.is_empty() {
            return;
        }
        if self.mode == Mode::Select && self.draft.len() > 1 {
            if let Some(index) = self.selected {
                let first = self.draft[0];
                let last = *self.draft.last().unwrap();
                let (dx, dy) = (last.x - first.x, last.y - first.y);
                if dx.hypot(dy) >= 1.0 {
                    self.checkpoint();
                    for point in &mut self.state.marks[index].points {
                        point.x += dx;
                        point.y += dy;
                    }
                }
            }
        } else if self.mode == Mode::Crop && self.draft.len() > 1 {
            let first = self.draft[0];
            let last = *self.draft.last().unwrap();
            let x = first.x.min(last.x).floor() as u32;
            let y = first.y.min(last.y).floor() as u32;
            let right = first.x.max(last.x).ceil().min(self.source.width() as f32) as u32;
            let bottom = first.y.max(last.y).ceil().min(self.source.height() as f32) as u32;
            if right > x && bottom > y {
                self.checkpoint();
                self.state.crop = Crop {
                    x,
                    y,
                    width: right - x,
                    height: bottom - y,
                };
                self.selected = None;
            }
        } else if let Some(tool) = self.mode.tool() {
            if self.mode == Mode::Text && (self.text.is_empty() || self.font.is_none()) {
                self.status = "Enter text and ensure a font is available".into();
            } else if self.mode == Mode::Step && self.font.is_none() {
                self.status = "A font is required for numbered steps".into();
            } else {
                self.checkpoint();
                let step = self
                    .state
                    .marks
                    .iter()
                    .filter(|mark| matches!(mark.tool, Tool::Step))
                    .count()
                    + 1;
                self.state.marks.push(Mark {
                    tool,
                    points: self.draft.clone(),
                    color: self.color.to_array(),
                    width: self.width,
                    text: self.text.clone(),
                    font_size: None,
                    blur_radius: None,
                    text_style: None,
                    step,
                });
            }
        }
        self.draft.clear();
    }
}

impl eframe::App for Editor {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if ctx.input(|input| input.viewport().close_requested())
            && !self.close_approved
            && self.saved_revision != self.state.revision
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.confirm_close = true;
        }
        if self.confirm_close {
            egui::Window::new(tr("Unsaved changes", "Несохранённые изменения"))
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .show(&ctx, |ui| {
                    ui.label(tr(
                        "Close without saving this edit?",
                        "Закрыть редактор без сохранения изменений?",
                    ));
                    ui.horizontal(|ui| {
                        if ui.button(tr("Keep editing", "Продолжить правку")).clicked()
                        {
                            self.confirm_close = false;
                        }
                        if ui
                            .button(tr("Discard changes", "Отбросить изменения"))
                            .clicked()
                        {
                            self.close_approved = true;
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                    });
                });
        }
        ui.horizontal_wrapped(|ui| {
            for (mode, label) in [
                (Mode::Select, tr("Select", "Выделить")),
                (Mode::Crop, tr("Crop", "Обрезка")),
                (Mode::Arrow, tr("Arrow", "Стрелка")),
                (Mode::Line, tr("Line", "Линия")),
                (Mode::Pen, tr("Pen", "Карандаш")),
                (Mode::Rectangle, tr("Rectangle", "Прямоугольник")),
                (Mode::Ellipse, tr("Ellipse", "Эллипс")),
                (Mode::Text, tr("Text", "Текст")),
                (Mode::Step, tr("Step", "Номер")),
                (Mode::Highlight, tr("Highlight", "Подсветка")),
                (Mode::Blur, tr("Blur", "Размытие")),
                (Mode::Pixelate, tr("Pixelate", "Пикселизация")),
                (Mode::Redact, tr("Black out", "Скрыть чёрным")),
            ] {
                if ui.selectable_label(self.mode == mode, label).clicked() {
                    self.mode = mode;
                    self.draft.clear();
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.color_edit_button_srgba(&mut self.color);
            ui.add(egui::Slider::new(&mut self.width, 1.0..=64.0).text("Width"));
            if self.mode == Mode::Text {
                ui.label("Text:");
                ui.text_edit_singleline(&mut self.text);
            }
            if ui
                .add_enabled(!self.undo.is_empty(), egui::Button::new("Undo"))
                .clicked()
            {
                if let Some(state) = self.undo.pop() {
                    self.redo.push(std::mem::replace(&mut self.state, state));
                    self.selected = None;
                    self.dirty = true;
                }
            }
            if ui
                .add_enabled(!self.redo.is_empty(), egui::Button::new("Redo"))
                .clicked()
            {
                if let Some(state) = self.redo.pop() {
                    self.undo.push(std::mem::replace(&mut self.state, state));
                    self.selected = None;
                    self.dirty = true;
                }
            }
            if ui
                .add_enabled(
                    self.selected.is_some(),
                    egui::Button::new("Delete selected"),
                )
                .clicked()
            {
                if let Some(index) = self.selected.take() {
                    self.checkpoint();
                    self.state.marks.remove(index);
                }
            }
            if ui.button("Reset crop").clicked() {
                self.checkpoint();
                self.state.crop = Crop {
                    x: 0,
                    y: 0,
                    width: self.source.width(),
                    height: self.source.height(),
                };
            }
            if ui
                .button(tr("Save PNG copy", "Сохранить копию PNG"))
                .clicked()
            {
                self.refresh(ui.ctx());
                self.status = match self.save() {
                    Ok(path) => {
                        self.saved_revision = self.state.revision;
                        self.confirm_close = false;
                        format!("{} {}", tr("Saved:", "Сохранено:"), path.display())
                    }
                    Err(error) => error,
                };
            }
            if ui.button(tr("Copy image", "Копировать картинку")).clicked() {
                self.refresh(ui.ctx());
                if let Some(image) = &self.rendered {
                    ui.ctx().copy_image(ColorImage::from_rgba_unmultiplied(
                        [image.width() as usize, image.height() as usize],
                        image.as_raw(),
                    ));
                    self.status = "Image sent to clipboard".into();
                }
            }
        });
        if !self.status.is_empty() {
            ui.label(&self.status);
        }
        ui.separator();
        self.refresh(ui.ctx());
        let Some(texture) = &self.texture else {
            return;
        };
        let available = ui.available_size().max(Vec2::splat(1.0));
        let size = Vec2::new(self.state.crop.width as f32, self.state.crop.height as f32);
        let scale = (available.x / size.x).min(available.y / size.y).min(1.0);
        let (rect, response) = ui.allocate_exact_size(size * scale, Sense::click_and_drag());
        ui.painter().image(
            texture.id(),
            rect,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
        let crop = self.state.crop;
        let to_point = |pos: Pos2| Point {
            x: ((pos.x - rect.left()) / scale + crop.x as f32)
                .clamp(crop.x as f32, (crop.x + crop.width) as f32),
            y: ((pos.y - rect.top()) / scale + crop.y as f32)
                .clamp(crop.y as f32, (crop.y + crop.height) as f32),
        };
        if response.clicked() {
            if let Some(pos) = response.interact_pointer_pos() {
                let point = to_point(pos);
                if self.mode == Mode::Select {
                    self.selected = self
                        .state
                        .marks
                        .iter()
                        .rposition(|mark| render::hit_mark(mark, point, 6.0 / scale));
                } else if matches!(self.mode, Mode::Text | Mode::Step) {
                    self.draft = vec![point];
                    self.finish_draft();
                }
            }
        }
        if response.drag_started() && !matches!(self.mode, Mode::Text | Mode::Step) {
            if let Some(pos) = response.interact_pointer_pos() {
                let point = to_point(pos);
                if self.mode == Mode::Select {
                    self.selected = self
                        .state
                        .marks
                        .iter()
                        .rposition(|mark| render::hit_mark(mark, point, 8.0 / scale));
                }
                if self.mode != Mode::Select || self.selected.is_some() {
                    self.draft = vec![point];
                }
            }
        }
        if response.dragged() && !self.draft.is_empty() {
            if let Some(pos) = response.interact_pointer_pos() {
                let point = to_point(pos);
                if matches!(self.mode, Mode::Pen | Mode::Highlight) {
                    self.draft.push(point);
                } else if self.draft.len() == 1 {
                    self.draft.push(point);
                } else {
                    self.draft[1] = point;
                }
            }
        }
        if self.draft.len() > 1 {
            let points: Vec<Pos2> = self
                .draft
                .iter()
                .map(|p| {
                    Pos2::new(
                        rect.left() + (p.x - self.state.crop.x as f32) * scale,
                        rect.top() + (p.y - self.state.crop.y as f32) * scale,
                    )
                })
                .collect();
            let stroke = Stroke::new((self.width * scale).max(1.0), self.color);
            if matches!(
                self.mode,
                Mode::Crop
                    | Mode::Rectangle
                    | Mode::Blur
                    | Mode::Pixelate
                    | Mode::Redact
                    | Mode::Ellipse
            ) {
                ui.painter().rect_stroke(
                    Rect::from_two_pos(points[0], *points.last().unwrap()),
                    0.0,
                    stroke,
                    StrokeKind::Inside,
                );
            } else {
                ui.painter().add(egui::Shape::line(points, stroke));
            }
        }
        if response.drag_stopped() {
            self.finish_draft();
        }
        if self.selected.is_some() {
            ui.label("Mark selected. Use Delete selected to remove it.");
        }
    }
}
