use ab_glyph::{Font, FontArc, ScaleFont, point};
use image::{Rgba, RgbaImage, imageops};

#[derive(Clone, Copy, Debug, serde::Deserialize)]
pub(super) struct Point {
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Copy, Debug, serde::Deserialize)]
pub(super) struct Crop {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Tool {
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

#[derive(Clone, Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Mark {
    pub tool: Tool,
    pub points: Vec<Point>,
    pub color: [u8; 4],
    pub width: f32,
    pub text: String,
    pub step: usize,
    pub font_size: Option<f32>,
    pub blur_radius: Option<f32>,
}

fn step_radius(mark: &Mark, size: f32) -> f32 {
    12.0_f32
        .max(size * 0.86)
        .max(size * mark.step.to_string().len() as f32 * 0.36 + 6.0)
}

// Match imageproc's glyph layout and center the painted pixels, not the font line box.
fn text_pixel_center(font: &FontArc, size: f32, text: &str) -> (f32, f32) {
    let font = font.as_scaled(size);
    let mut advance = 0.0;
    let mut previous = None;
    let mut bounds: Option<(f32, f32, f32, f32)> = None;
    for c in text.chars() {
        let id = font.glyph_id(c);
        let glyph = id.with_scale_and_position(size, point(advance, font.ascent()));
        advance += font.h_advance(id);
        if let Some(glyph) = font.outline_glyph(glyph) {
            if let Some(previous) = previous {
                advance += font.kern(id, previous);
            }
            previous = Some(id);
            let b = glyph.px_bounds();
            bounds = Some(match bounds {
                Some((x0, y0, x1, y1)) => (
                    x0.min(b.min.x),
                    y0.min(b.min.y),
                    x1.max(b.max.x),
                    y1.max(b.max.y),
                ),
                None => (b.min.x, b.min.y, b.max.x, b.max.y),
            });
        }
    }
    bounds.map_or((0.0, 0.0), |(x0, y0, x1, y1)| {
        ((x0 + x1) / 2.0, (y0 + y1) / 2.0)
    })
}

fn distance_to_segment(p: Point, a: Point, b: Point) -> f32 {
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let length = dx * dx + dy * dy;
    let t = if length > 0.0 {
        (((p.x - a.x) * dx + (p.y - a.y) * dy) / length).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (p.x - a.x - t * dx).hypot(p.y - a.y - t * dy)
}

fn bounds(mark: &Mark) -> Option<(f32, f32, f32, f32)> {
    let a = *mark.points.first()?;
    let b = *mark.points.last()?;
    if !a.x.is_finite() || !a.y.is_finite() || !b.x.is_finite() || !b.y.is_finite() {
        return None;
    }
    Some((a.x.min(b.x), a.y.min(b.y), a.x.max(b.x), a.y.max(b.y)))
}

pub(super) fn hit_mark(mark: &Mark, point: Point, tolerance: f32) -> bool {
    let Some((x0, y0, x1, y1)) = bounds(mark) else {
        return false;
    };
    let r = (mark.width.max(1.0) / 2.0 + tolerance.max(0.0)).max(1.0);
    let a = mark.points[0];
    let b = *mark.points.last().unwrap();
    match mark.tool {
        Tool::Line | Tool::Arrow => distance_to_segment(point, a, b) <= r,
        Tool::Pen | Tool::Highlight => {
            mark.points
                .windows(2)
                .any(|p| distance_to_segment(point, p[0], p[1]) <= r)
                || (mark.points.len() == 1 && distance_to_segment(point, a, a) <= r)
        }
        Tool::Rectangle => {
            point.x >= x0 - r
                && point.x <= x1 + r
                && point.y >= y0 - r
                && point.y <= y1 + r
                && (point.x - x0 <= r
                    || x1 - point.x <= r
                    || point.y - y0 <= r
                    || y1 - point.y <= r)
        }
        Tool::Ellipse => {
            let rx = ((x1 - x0) / 2.0).max(0.5);
            let ry = ((y1 - y0) / 2.0).max(0.5);
            let d = ((point.x - (x0 + x1) / 2.0) / rx).hypot((point.y - (y0 + y1) / 2.0) / ry);
            (d - 1.0).abs() * rx.min(ry) <= r
        }
        Tool::Text => {
            let size = mark.font_size.unwrap_or(mark.width.max(12.0));
            let lines: Vec<_> = mark.text.split('\n').collect();
            let longest = lines
                .iter()
                .map(|line| line.chars().count())
                .max()
                .unwrap_or(0);
            point.x >= a.x - r
                && point.x <= a.x + size * longest as f32 + r
                && point.y >= a.y - r
                && point.y <= a.y + size * (1.0 + (lines.len() - 1) as f32 * 1.25) + r
        }
        Tool::Step => {
            (point.x - a.x).hypot(point.y - a.y)
                <= step_radius(mark, mark.font_size.unwrap_or(mark.width.max(12.0))) + r
        }
        Tool::Blur | Tool::Pixelate | Tool::Redact => {
            point.x >= x0 - r && point.x <= x1 + r && point.y >= y0 - r && point.y <= y1 + r
        }
    }
}

fn blend(image: &mut RgbaImage, x: u32, y: u32, color: [u8; 4]) {
    use image::Pixel;
    image.get_pixel_mut(x, y).blend(&Rgba(color));
}

// Rasterize only the intersection of the shape's bounding box and the crop.
fn paint<F: Fn(Point) -> bool>(
    image: &mut RgbaImage,
    crop: Crop,
    rect: (f32, f32, f32, f32),
    color: [u8; 4],
    contains: F,
) {
    let x0 = (rect.0 - crop.x as f32)
        .floor()
        .max(0.0)
        .min(image.width() as f32) as u32;
    let y0 = (rect.1 - crop.y as f32)
        .floor()
        .max(0.0)
        .min(image.height() as f32) as u32;
    let x1 = (rect.2 - crop.x as f32)
        .ceil()
        .max(0.0)
        .min(image.width() as f32) as u32;
    let y1 = (rect.3 - crop.y as f32)
        .ceil()
        .max(0.0)
        .min(image.height() as f32) as u32;
    for y in y0..y1 {
        for x in x0..x1 {
            if contains(Point {
                x: crop.x as f32 + x as f32 + 0.5,
                y: crop.y as f32 + y as f32 + 0.5,
            }) {
                blend(image, x, y, color);
            }
        }
    }
}

fn stroke(image: &mut RgbaImage, crop: Crop, a: Point, b: Point, width: f32, color: [u8; 4]) {
    let r = width.max(1.0) / 2.0;
    paint(
        image,
        crop,
        (
            a.x.min(b.x) - r,
            a.y.min(b.y) - r,
            a.x.max(b.x) + r,
            a.y.max(b.y) + r,
        ),
        color,
        |p| distance_to_segment(p, a, b) <= r,
    );
}

fn region(image: &RgbaImage, crop: Crop, mark: &Mark) -> Option<(u32, u32, u32, u32)> {
    let (x0, y0, x1, y1) = bounds(mark)?;
    let x0 = (x0 - crop.x as f32)
        .floor()
        .clamp(0.0, image.width() as f32) as u32;
    let y0 = (y0 - crop.y as f32)
        .floor()
        .clamp(0.0, image.height() as f32) as u32;
    let x1 = (x1 - crop.x as f32).ceil().clamp(0.0, image.width() as f32) as u32;
    let y1 = (y1 - crop.y as f32)
        .ceil()
        .clamp(0.0, image.height() as f32) as u32;
    (x1 > x0 && y1 > y0).then_some((x0, y0, x1 - x0, y1 - y0))
}

pub(super) fn render(
    source: &RgbaImage,
    crop: Crop,
    marks: &[Mark],
    font: Option<&FontArc>,
) -> RgbaImage {
    let x = crop.x.min(source.width());
    let y = crop.y.min(source.height());
    let crop = Crop {
        x,
        y,
        width: crop.width.min(source.width() - x),
        height: crop.height.min(source.height() - y),
    };
    let mut output = imageops::crop_imm(source, crop.x, crop.y, crop.width, crop.height).to_image();
    for mark in marks {
        let Some((x0, y0, x1, y1)) = bounds(mark) else {
            continue;
        };
        if !mark.width.is_finite()
            || mark
                .points
                .iter()
                .any(|p| !p.x.is_finite() || !p.y.is_finite())
        {
            continue;
        }
        let a = mark.points[0];
        let b = *mark.points.last().unwrap();
        let width = mark.width.clamp(1.0, 512.0);
        match mark.tool {
            Tool::Line | Tool::Arrow => {
                stroke(&mut output, crop, a, b, width, mark.color);
                if mark.tool == Tool::Arrow {
                    let angle = (b.y - a.y).atan2(b.x - a.x);
                    let size = (width * 4.0).max(12.0);
                    for offset in [-0.55_f32, 0.55] {
                        let tip = Point {
                            x: b.x - size * (angle + offset).cos(),
                            y: b.y - size * (angle + offset).sin(),
                        };
                        stroke(&mut output, crop, b, tip, width, mark.color);
                    }
                }
            }
            Tool::Pen | Tool::Highlight => {
                let mut color = mark.color;
                if mark.tool == Tool::Highlight {
                    color[3] = color[3].min(96);
                }
                if mark.points.len() == 1 {
                    stroke(&mut output, crop, a, a, width, color);
                }
                for pair in mark.points.windows(2) {
                    stroke(&mut output, crop, pair[0], pair[1], width, color);
                }
            }
            Tool::Rectangle => {
                let p = [
                    Point { x: x0, y: y0 },
                    Point { x: x1, y: y0 },
                    Point { x: x1, y: y1 },
                    Point { x: x0, y: y1 },
                ];
                for i in 0..4 {
                    stroke(&mut output, crop, p[i], p[(i + 1) % 4], width, mark.color);
                }
            }
            Tool::Ellipse => {
                let rx = ((x1 - x0) / 2.0).max(0.5);
                let ry = ((y1 - y0) / 2.0).max(0.5);
                let r = width / 2.0;
                paint(
                    &mut output,
                    crop,
                    (x0 - r, y0 - r, x1 + r, y1 + r),
                    mark.color,
                    |p| {
                        let d = ((p.x - (x0 + x1) / 2.0) / rx).hypot((p.y - (y0 + y1) / 2.0) / ry);
                        (d - 1.0).abs() * rx.min(ry) <= r
                    },
                );
            }
            Tool::Text | Tool::Step => {
                let size = mark.font_size.unwrap_or(width.max(12.0));
                if mark.tool == Tool::Step {
                    let radius = step_radius(mark, size);
                    paint(
                        &mut output,
                        crop,
                        (a.x - radius, a.y - radius, a.x + radius, a.y + radius),
                        mark.color,
                        |p| (p.x - a.x).hypot(p.y - a.y) <= radius,
                    );
                }
                if let Some(font) = font {
                    // Explicit sizes use the same CSS pixel units as the selection box.
                    let glyph_size = if mark.font_size.is_some() {
                        font.units_per_em()
                            .map_or(size, |units| size * font.height_unscaled() / units)
                    } else {
                        size
                    };
                    let text = if mark.tool == Tool::Step {
                        mark.step.to_string()
                    } else {
                        mark.text.clone()
                    };
                    let luminance = 299 * u32::from(mark.color[0])
                        + 587 * u32::from(mark.color[1])
                        + 114 * u32::from(mark.color[2]);
                    let contrast = if luminance >= 150_000 {
                        [0, 0, 0, 255]
                    } else {
                        [255, 255, 255, 255]
                    };
                    let mut layer = RgbaImage::new(output.width(), output.height());
                    for (line_index, line) in text.split('\n').enumerate() {
                        let (tx, ty, color) = if mark.tool == Tool::Step {
                            let (cx, cy) = text_pixel_center(font, glyph_size, line);
                            (a.x - cx, a.y - cy, contrast)
                        } else {
                            (a.x, a.y + line_index as f32 * size * 1.25, mark.color)
                        };
                        let x = (tx - crop.x as f32) as i32;
                        let y = (ty - crop.y as f32) as i32;
                        if mark.tool == Tool::Text {
                            for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
                                imageproc::drawing::draw_text_mut(
                                    &mut layer,
                                    Rgba(contrast),
                                    x.saturating_add(dx),
                                    y.saturating_add(dy),
                                    glyph_size,
                                    font,
                                    line,
                                );
                            }
                        }
                        imageproc::drawing::draw_text_mut(
                            &mut layer,
                            Rgba(color),
                            x,
                            y,
                            glyph_size,
                            font,
                            line,
                        );
                    }
                    imageops::overlay(&mut output, &layer, 0, 0);
                }
            }
            Tool::Blur | Tool::Pixelate | Tool::Redact => {
                let Some((x, y, w, h)) = region(&output, crop, mark) else {
                    continue;
                };
                match mark.tool {
                    Tool::Redact => {
                        for yy in y..y + h {
                            for xx in x..x + w {
                                output.put_pixel(xx, yy, Rgba([0, 0, 0, 255]));
                            }
                        }
                    }
                    Tool::Blur => {
                        let part = imageops::crop_imm(&output, x, y, w, h).to_image();
                        let blurred = imageops::blur(
                            &part,
                            mark.blur_radius.unwrap_or(width.clamp(2.0, 32.0)),
                        );
                        imageops::replace(&mut output, &blurred, x as i64, y as i64);
                    }
                    Tool::Pixelate => {
                        let block = (width as u32).clamp(4, 64);
                        for by in (y..y + h).step_by(block as usize) {
                            for bx in (x..x + w).step_by(block as usize) {
                                let ex = bx.saturating_add(block).min(x + w);
                                let ey = by.saturating_add(block).min(y + h);
                                let mut sum = [0u64; 4];
                                for yy in by..ey {
                                    for xx in bx..ex {
                                        for (s, c) in sum.iter_mut().zip(output.get_pixel(xx, yy).0)
                                        {
                                            *s += c as u64;
                                        }
                                    }
                                }
                                let count = u64::from(ex - bx) * u64::from(ey - by);
                                let color = Rgba(sum.map(|s| (s / count) as u8));
                                for yy in by..ey {
                                    for xx in bx..ex {
                                        output.put_pixel(xx, yy, color);
                                    }
                                }
                            }
                        }
                    }
                    _ => unreachable!(),
                }
            }
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redaction_is_opaque_and_does_not_modify_source() {
        let source = RgbaImage::from_pixel(4, 4, Rgba([200, 100, 50, 10]));
        let mark = Mark {
            tool: Tool::Redact,
            points: vec![Point { x: 1.0, y: 1.0 }, Point { x: 3.0, y: 3.0 }],
            color: [255; 4],
            width: 1.0,
            text: String::new(),
            font_size: None,
            blur_radius: None,
            step: 1,
        };
        let result = render(
            &source,
            Crop {
                x: 0,
                y: 0,
                width: 4,
                height: 4,
            },
            &[mark],
            None,
        );
        assert_eq!(*result.get_pixel(1, 1), Rgba([0, 0, 0, 255]));
        assert_eq!(*source.get_pixel(1, 1), Rgba([200, 100, 50, 10]));
        assert_eq!(*result.get_pixel(0, 0), *source.get_pixel(0, 0));
    }

    #[test]
    fn blur_radius_changes_output_and_step_radius_scales() {
        let mut source = RgbaImage::from_pixel(32, 32, Rgba([0, 0, 0, 255]));
        source.put_pixel(16, 16, Rgba([255; 4]));
        let mut mark = Mark {
            tool: Tool::Blur,
            points: vec![Point { x: 0.0, y: 0.0 }, Point { x: 32.0, y: 32.0 }],
            color: [255; 4],
            width: 4.0,
            text: String::new(),
            step: 1,
            font_size: None,
            blur_radius: Some(1.0),
        };
        let crop = Crop {
            x: 0,
            y: 0,
            width: 32,
            height: 32,
        };
        let narrow = render(&source, crop, &[mark.clone()], None);
        mark.blur_radius = Some(8.0);
        let wide = render(&source, crop, &[mark.clone()], None);
        assert!(narrow.get_pixel(16, 16)[0] > wide.get_pixel(16, 16)[0]);
        mark.step = 10000;
        assert!((step_radius(&mark, 40.0) - 78.0).abs() < 0.01);
    }

    #[test]
    fn crop_and_region_are_clipped() {
        let source = RgbaImage::from_pixel(4, 4, Rgba([255; 4]));
        let mark = Mark {
            tool: Tool::Redact,
            points: vec![Point { x: -10.0, y: -10.0 }, Point { x: 10.0, y: 10.0 }],
            color: [0; 4],
            width: 1.0,
            text: String::new(),
            font_size: None,
            blur_radius: None,
            step: 0,
        };
        let result = render(
            &source,
            Crop {
                x: 3,
                y: 2,
                width: 20,
                height: 20,
            },
            &[mark],
            None,
        );
        assert_eq!(result.dimensions(), (1, 2));
        assert!(result.pixels().all(|p| *p == Rgba([0, 0, 0, 255])));
    }
}
