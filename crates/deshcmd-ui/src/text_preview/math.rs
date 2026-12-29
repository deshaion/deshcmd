use super::{Arc, Color32, FontId, LayoutJob, Range, Rect, Ui, egui, pos2, vec2};
use egui::cache::{ComputerMut, FrameCache};
use egui::emath::GuiRounding;
use std::sync::{
    OnceLock,
    atomic::{AtomicBool, Ordering},
    mpsc::{SyncSender, sync_channel},
};

const QUEUE_CAPACITY: usize = 64;
// Bound the textures retained by a preview independently of the worker backlog.
const MAX_TEXTURE_PIXELS: usize = 16 * 1024 * 1024;

#[derive(Default)]
pub(super) struct Budget {
    pixels: usize,
    queue_full: bool,
}

const PLACEHOLDER: char = '\u{a0}';

#[derive(Clone)]
pub(super) struct Equation {
    texture: egui::TextureHandle,
    size: egui::Vec2,
    ascent: f32,
}

#[derive(Clone, Copy, Hash)]
struct Key<'a> {
    source: &'a str,
    display: bool,
    size: u32,
    density: u32,
    color: Color32,
}

#[derive(Default)]
struct Pending {
    queued: AtomicBool,
    result: OnceLock<Option<Equation>>,
}

#[derive(Default)]
struct Cache;
impl ComputerMut<Key<'_>, Arc<Pending>> for Cache {
    fn compute(&mut self, _: Key<'_>) -> Arc<Pending> {
        Arc::default()
    }
}

struct Work {
    ctx: egui::Context,
    source: String,
    display: bool,
    size: f32,
    density: f32,
    color: Color32,
    pending: Arc<Pending>,
}

fn worker() -> Option<&'static SyncSender<Work>> {
    static WORKER: OnceLock<Option<SyncSender<Work>>> = OnceLock::new();
    WORKER
        .get_or_init(|| {
            let (tx, rx) = sync_channel::<Work>(QUEUE_CAPACITY);
            std::thread::Builder::new()
                .name("preview-math".into())
                .spawn(move || {
                    while let Ok(work) = rx.recv() {
                        // Keep a failed render isolated to its expression.
                        let equation =
                            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                work.render()
                            }))
                            .ok()
                            .flatten();
                        let _ = work.pending.result.set(equation);
                        work.ctx.request_repaint();
                    }
                })
                .ok()?;
            Some(tx)
        })
        .as_ref()
}

impl Work {
    fn render(&self) -> Option<Equation> {
        use ratex_types::{color::Color, math_style::MathStyle};
        let parsed = ratex_parser::parse(&self.source).ok()?;
        let options = ratex_layout::LayoutOptions {
            style: if self.display {
                MathStyle::Display
            } else {
                MathStyle::Text
            },
            color: Color {
                r: f32::from(self.color.r()) / 255.,
                g: f32::from(self.color.g()) / 255.,
                b: f32::from(self.color.b()) / 255.,
                a: 1.,
            },
            ..Default::default()
        };
        let tree = ratex_layout::layout(&parsed, &options);
        ratex_layout::validate_layout(&tree).ok()?;
        let list = ratex_layout::to_display_list(&tree);
        let pixels_per_em = f64::from(self.size * self.density);
        if list.items.is_empty()
            || !(0. ..=2048.).contains(&(list.width * pixels_per_em))
            || !(0. ..=512.).contains(&((list.height + list.depth) * pixels_per_em))
        {
            return None;
        }
        // Supersample small glyphs on the worker. Keep the cached texture at
        // screen resolution and limit transient memory for large equations.
        let samples = if self.density < 2.
            && list.width * (list.height + list.depth) * pixels_per_em.powi(2) < 131_072.
        {
            3
        } else {
            1
        };
        let bytes = ratex_render::render_to_png(
            &list,
            &ratex_render::RenderOptions {
                font_size: self.size,
                device_pixel_ratio: self.density * samples as f32,
                padding: 1.,
                background_color: Color {
                    r: 0.,
                    g: 0.,
                    b: 0.,
                    a: 0.,
                },
                ..Default::default()
            },
        )
        .ok()?;
        let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
        decoder.set_transformations(png::Transformations::normalize_to_color8());
        let mut reader = decoder.read_info().ok()?;
        let mut pixels = vec![0; reader.output_buffer_size()?];
        let frame = reader.next_frame(&mut pixels).ok()?;
        if frame.color_type != png::ColorType::Rgba {
            return None;
        }
        let image = resolve_coverage(
            &pixels[..frame.buffer_size()],
            frame.width as usize,
            samples,
        );
        let size = vec2(image.width() as f32, image.height() as f32) / self.density;
        let texture =
            self.ctx
                .load_texture("document equation", image, egui::TextureOptions::LINEAR);
        Some(Equation {
            texture,
            size,
            ascent: (list.height as f32 * self.size + 1.).max(0.),
        })
    }
}

/// Average coverage before applying the same contrast adjustment as egui text.
/// Weight colors by coverage so transparent pixels do not darken stroke edges.
fn resolve_coverage(rgba: &[u8], width: usize, samples: usize) -> egui::ColorImage {
    use egui::epaint::FontColorTransferFunction;
    let stride = width * 4;
    let height = rgba.len() / stride;
    let size = [width.div_ceil(samples), height.div_ceil(samples)];
    let mut pixels = Vec::with_capacity(size[0] * size[1]);
    for rows in rgba.chunks(stride * samples) {
        for x in (0..width).step_by(samples) {
            let mut alpha = 0;
            let mut rgb = [0u32; 3];
            for row in rows.chunks_exact(stride) {
                for pixel in row[x * 4..(x + samples).min(width) * 4].chunks_exact(4) {
                    let a = u32::from(pixel[3]);
                    alpha += a;
                    for channel in 0..3 {
                        rgb[channel] += a * u32::from(pixel[channel]);
                    }
                }
            }
            if alpha == 0 {
                pixels.push(Color32::TRANSPARENT);
                continue;
            }
            let [r, g, b] = rgb.map(|sum| ((sum + alpha / 2) / alpha) as u8);
            let coverage = alpha as f32 / (255 * samples * samples) as f32;
            let transfer = if Color32::from_rgb(r, g, b).intensity() > 0.5 {
                FontColorTransferFunction::DARK_MODE_DEFAULT
            } else {
                FontColorTransferFunction::LIGHT_MODE_DEFAULT
            };
            let a = (transfer.alpha_from_coverage(coverage) * 255.).round() as u8;
            pixels.push(Color32::from_rgba_unmultiplied(r, g, b, a));
        }
    }
    egui::ColorImage::new(size, pixels)
}

pub(super) fn get(
    budget: &mut Budget,
    ui: &Ui,
    text: &str,
    display: bool,
    font: &FontId,
    color: Color32,
) -> Option<Equation> {
    if budget.pixels >= MAX_TEXTURE_PIXELS {
        return None;
    }
    let delimiter = if display { "$$" } else { "$" };
    let source = text.strip_prefix(delimiter)?.strip_suffix(delimiter)?;
    if source.trim().is_empty() || source.len() > 2048 {
        return None;
    }
    let size = font.size;
    let density = ui.ctx().pixels_per_point().clamp(1., 4.);
    let key = Key {
        source,
        display,
        size: size.to_bits(),
        density: density.to_bits(),
        color,
    };
    let pending = ui.ctx().memory_mut(|memory| {
        memory
            .caches
            .cache::<FrameCache<Arc<Pending>, Cache>>()
            .get(key)
            .clone()
    });
    if let Some(result) = pending.result.get() {
        let equation = result.as_ref()?;
        let [width, height] = equation.texture.size();
        budget.pixels += width * height;
        return Some(equation.clone());
    }
    // Revisit pending entries after a worker repaint without resubmitting
    // cached formulas or allocating more work once the queue fills.
    if !budget.queue_full
        && let Some(tx) = worker()
        && !pending.queued.swap(true, Ordering::Relaxed)
        && tx
            .try_send(Work {
                ctx: ui.ctx().clone(),
                source: source.to_owned(),
                display,
                size,
                density,
                color,
                pending: pending.clone(),
            })
            .is_err()
    {
        budget.queue_full = true;
        pending.queued.store(false, Ordering::Relaxed);
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(50));
    }
    None
}

pub(super) struct Slot {
    pub section: usize,
    pub equation: Equation,
    pub display: bool,
}

pub(super) struct Placement<'a> {
    source: &'a str,
    bytes: Range<usize>,
    character: usize,
    equation: &'a Equation,
    display: bool,
    size: egui::Vec2,
    rect: Rect,
}

pub(super) fn substitute<'a>(
    ui: &Ui,
    job: &mut LayoutJob,
    original: &'a str,
    slots: &'a [Slot],
    width: f32,
) -> Vec<Placement<'a>> {
    let mut placements = Vec::with_capacity(slots.len());
    let mut slots = slots.iter().peekable();
    let mut bytes = 0;
    let mut character = 0;
    let glyph_width =
        ui.fonts_mut(|fonts| fonts.glyph_width(&FontId::proportional(16.), PLACEHOLDER));
    if glyph_width <= 0. {
        return placements;
    }
    job.text.clear();
    for (index, section) in job.sections.iter_mut().enumerate() {
        let range = section.byte_range.start.0..section.byte_range.end.0;
        let text = &original[range.clone()];
        let start = job.text.len();
        if slots.peek().is_some_and(|slot| slot.section == index) {
            let slot = slots.next().unwrap();
            let size = slot.equation.size * (width.max(1.) / slot.equation.size.x).min(1.);
            character += original[bytes..range.start].chars().count();
            placements.push(Placement {
                source: text,
                bytes: range.clone(),
                character,
                equation: &slot.equation,
                display: slot.display,
                size,
                rect: Rect::NOTHING,
            });
            character += 1;
            bytes = range.end;
            job.text.push(PLACEHOLDER);
            let font_size = section.format.font_id.size;
            let baseline_offset = font_size * 0.3;
            let ascent = slot.equation.ascent * (size.y / slot.equation.size.y);
            let descent = size.y - ascent;
            // The invisible space is one indivisible glyph with the equation's advance.
            section.format = egui::TextFormat {
                font_id: FontId::proportional(16. * size.x / glyph_width),
                line_height: Some(if slot.display {
                    size.y + 4.
                } else {
                    ((ascent - baseline_offset).max(descent + baseline_offset) * 2. + 2.)
                        .max(font_size)
                }),
                color: Color32::TRANSPARENT,
                ..Default::default()
            };
        } else {
            job.text.push_str(text);
            section.format.valign = egui::Align::Center;
        }
        section.byte_range = start.into()..job.text.len().into();
    }
    placements
}

pub(super) fn translated_byte(placements: &[Placement<'_>], byte: usize) -> usize {
    let removed: usize = placements
        .iter()
        .take_while(|p| p.bytes.end <= byte)
        .map(|p| p.bytes.len() - PLACEHOLDER.len_utf8())
        .sum();
    byte - removed
}

pub(super) fn restore(
    mut galley: Arc<egui::Galley>,
    original: &LayoutJob,
    placements: &mut [Placement<'_>],
    width: f32,
) -> Option<Arc<egui::Galley>> {
    if placements.is_empty() {
        return Some(galley);
    }
    let character_count = galley.text().chars().count();
    let galley_mut = Arc::make_mut(&mut galley);
    galley_mut.job = Arc::new(original.clone());
    let mut next = placements.iter_mut().peekable();
    let mut start = 0;
    for row in &mut galley_mut.rows {
        let count = row.glyphs.len();
        let end = start + count;
        let row_pos = row.pos;
        let row_height = row.height();
        let baseline = row
            .glyphs
            .iter()
            .find(|glyph| glyph.chr != PLACEHOLDER)
            .map(|glyph| glyph.pos.y);
        let mut added = 0;
        while next.peek().is_some_and(|p| p.character < end) {
            let placement = next.next().unwrap();
            let column = placement.character.checked_sub(start)? + added;
            let glyph = *row
                .glyphs
                .get(column)
                .filter(|glyph| glyph.chr == PLACEHOLDER)?;
            let ascent = placement.equation.ascent * (placement.size.y / placement.equation.size.y);
            let y = if placement.display {
                (row_height - placement.size.y) * 0.5
            } else {
                baseline
                    .map_or((row_height - placement.size.y) * 0.5, |y| y - ascent)
                    .clamp(0., (row_height - placement.size.y).max(0.))
            };
            let x = if placement.display {
                (width - placement.size.x).max(0.) * 0.5 - row_pos.x
            } else {
                glyph.pos.x
            };
            placement.rect = Rect::from_min_size(row_pos + vec2(x, y), placement.size);
            // Restore one cursor position per source character after line wrapping.
            // Selection, links and copying continue to use the original document.
            let characters = placement.source.chars().count();
            let advance = if placement.display {
                placement.size.x
            } else {
                glyph.advance_width
            } / characters as f32;
            let glyphs = placement.source.chars().enumerate().map(|(i, chr)| {
                let mut cursor = glyph;
                cursor.chr = chr;
                cursor.pos.x = x + i as f32 * advance;
                cursor.advance_width = advance;
                cursor
            });
            let row = Arc::make_mut(&mut row.row);
            row.glyphs.splice(column..column + 1, glyphs);
            if placement.display {
                row.size.x = x + placement.size.x;
                galley_mut.rect.max.x = galley_mut.rect.max.x.max(placement.rect.right());
            }
            added += characters - 1;
        }
        start = end + usize::from(row.ends_with_newline);
    }
    (start == character_count && next.peek().is_none()).then_some(galley)
}

pub(super) fn paint(painter: &egui::Painter, origin: egui::Pos2, placements: &[Placement<'_>]) {
    for placement in placements {
        let rect = placement
            .rect
            .translate(origin.to_vec2())
            .round_to_pixels(painter.pixels_per_point());
        if painter.clip_rect().intersects(rect) {
            painter.image(
                placement.equation.texture.id(),
                rect,
                Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)),
                Color32::WHITE,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(ctx: &egui::Context, source: &str, display: bool) -> Option<Equation> {
        Work {
            ctx: ctx.clone(),
            source: source.into(),
            display,
            size: 16.,
            density: 2.,
            color: Color32::WHITE,
            pending: Arc::default(),
        }
        .render()
    }

    #[test]
    fn supersampling_preserves_fine_strokes_and_transparent_padding() {
        let mut rgba = [0; 4 * 4 * 3];
        for row in rgba.chunks_exact_mut(16) {
            row[..4].copy_from_slice(&[238, 238, 238, 255]);
        }
        let image = resolve_coverage(&rgba, 4, 3);
        assert_eq!(image.size, [2, 1]);
        // A light stroke covering one third of a pixel receives egui's dark-mode boost.
        assert_eq!(
            image.pixels[0],
            Color32::from_rgba_unmultiplied(238, 238, 238, 142)
        );
        assert_eq!(image.pixels[1], Color32::TRANSPARENT);
        assert_eq!(resolve_coverage(&[0, 0, 0, 100], 1, 1).pixels[0].a(), 100);
    }

    #[test]
    fn centers_display_math_on_physical_pixels() {
        let ctx = egui::Context::default();
        let work = Work {
            ctx: ctx.clone(),
            source: r"S_t = \alpha \cdot X_t + (1 - \alpha) \cdot S_{t-1}".into(),
            display: true,
            size: 14.,
            density: 1.,
            color: Color32::from_gray(238),
            pending: Arc::default(),
        };
        let equation = work.render().unwrap();
        let mut frame = ctx.run_ui(egui::RawInput::default(), |ui| {
            let placement = Placement {
                source: &work.source,
                bytes: 0..work.source.len(),
                character: 0,
                equation: &equation,
                display: true,
                size: equation.size,
                rect: Rect::from_min_size(pos2(10.5, 4.25), equation.size),
            };
            paint(ui.painter(), pos2(0., 0.), &[placement]);
        });
        let rect = frame
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Mesh(mesh) if mesh.texture_id == equation.texture.id() => {
                    Some(mesh.calc_bounds())
                }
                _ => None,
            })
            .unwrap();
        frame.textures_delta.clear();
        assert_eq!(rect.size(), equation.texture.size_vec2());
        assert_eq!(rect.min.x.fract(), 0.);
        assert_eq!(rect.min.y.fract(), 0.);
    }

    #[test]
    fn renders_fractions_and_rejects_invalid_tex() {
        let ctx = egui::Context::default();
        let inline = render(&ctx, r"\frac{1}{2}", false).unwrap();
        let display = render(&ctx, r"\frac{1}{2}", true).unwrap();
        assert!(display.size.y > inline.size.y);
        assert!(display.ascent > 0.);
        assert!(render(&ctx, r"\frac{", true).is_none());
    }

    #[test]
    fn typeset_equations_keep_source_cursors_after_wrapping() {
        let ctx = egui::Context::default();
        let equation = render(&ctx, r"\frac{π}{2}", false).unwrap();
        let format = egui::TextFormat::simple(FontId::proportional(16.), Color32::WHITE);
        let mut original = LayoutJob::default();
        original.append("Café before ", 0., format.clone());
        original.append(r"$\frac{π}{2}$", 0., format.clone());
        // Force a separate section in this fixture, as the document builder does.
        original.sections[0].byte_range.end = "Café before ".len().into();
        original.sections.push(egui::text::LayoutSection {
            leading_space: 0.,
            byte_range: "Café before ".len().into()..original.text.len().into(),
            format: format.clone(),
        });
        original.append(
            " after",
            0.,
            egui::TextFormat {
                color: Color32::RED,
                ..format
            },
        );
        let slots = [Slot {
            section: 1,
            equation,
            display: false,
        }];
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let width = 85.;
            let mut job = original.clone();
            let mut placements = substitute(ui, &mut job, &original.text, &slots, width);
            assert_eq!(job.text, "Café before \u{a0} after");
            let galley = super::super::layout_document(ui, &job, &[], width, 16.);
            let galley = restore(galley, &original, &mut placements, width).unwrap();
            assert!(galley.rows.len() > 1);
            assert_eq!(galley.text(), original.text);
            assert_eq!(
                galley
                    .rows
                    .iter()
                    .map(|row| row.glyphs.len())
                    .sum::<usize>(),
                original.text.chars().count()
            );
            assert!(
                galley
                    .rows
                    .iter()
                    .any(|row| row.text().contains(r"$\frac{π}{2}$"))
            );
            assert!(placements[0].rect.is_positive());
        });
        output.textures_delta.clear();
    }
}
