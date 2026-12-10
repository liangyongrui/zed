use std::sync::{Arc, OnceLock};

use collections::{HashMap, HashSet};
use gpui::{
    App, AppContext as _, Context, Hsla, RenderImage, Rgba, SMOOTH_SVG_SCALE_FACTOR, SharedString,
    Task,
};
use math_render::{MathRenderOptions, render_latex_to_svg};

use super::Markdown;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct MathFormulaKey {
    tex: SharedString,
    display_mode: bool,
    color_rgba: u32,
    font_size_tenths: u32,
    font_family: SharedString,
}

#[derive(Clone)]
pub(crate) struct RenderedMathEntry {
    pub(crate) image: Arc<RenderImage>,
    pub(crate) logical_width: f32,
    pub(crate) logical_height: f32,
}

struct CachedMathFormula {
    rendered: Arc<OnceLock<anyhow::Result<RenderedMathEntry>>>,
    _task: Task<()>,
}

impl CachedMathFormula {
    fn new(
        tex: SharedString,
        display_mode: bool,
        color_hex: String,
        font_size_px: f32,
        font_family: SharedString,
        cx: &mut Context<Markdown>,
    ) -> Self {
        let rendered = Arc::new(OnceLock::<anyhow::Result<RenderedMathEntry>>::new());
        let svg_renderer = cx.svg_renderer();

        let task = cx.spawn({
            let rendered = rendered.clone();
            async move |this, cx| {
                let value = cx
                    .background_spawn(async move {
                        let options = MathRenderOptions {
                            font_size_px,
                            color_hex,
                            display_mode,
                            font_family: font_family.to_string(),
                        };
                        let math_svg = render_latex_to_svg(&tex, &options, Some(&svg_renderer))?;
                        let parsed = svg_renderer
                            .parse_svg(math_svg.svg.as_bytes())
                            .map_err(|error| anyhow::anyhow!("{error}"))?;
                        let image = svg_renderer
                            .render_parsed(&parsed, SMOOTH_SVG_SCALE_FACTOR)
                            .map_err(|error| anyhow::anyhow!("{error}"))?;
                        anyhow::Ok(RenderedMathEntry {
                            image,
                            logical_width: math_svg.width_px,
                            logical_height: math_svg.height_px,
                        })
                    })
                    .await;
                let _ = rendered.set(value);
                this.update(cx, |_, cx| {
                    cx.notify();
                })
                .ok();
            }
        });

        Self {
            rendered,
            _task: task,
        }
    }

    fn drop_image(&self, cx: &mut App) {
        if let Some(Ok(entry)) = self.rendered.get() {
            cx.drop_image(entry.image.clone(), None);
        }
    }
}

#[derive(Default, Clone)]
pub(crate) struct MathState {
    cache: HashMap<MathFormulaKey, Arc<CachedMathFormula>>,
}

impl MathState {
    pub(crate) fn clear(&mut self, cx: &mut App) {
        for cached in self.cache.values() {
            cached.drop_image(cx);
        }
        self.cache.clear();
    }

    pub(crate) fn has_pending_render(&self) -> bool {
        self.cache
            .values()
            .any(|cached| cached.rendered.get().is_none())
    }

    pub(crate) fn retain_formulas(
        &mut self,
        valid_formulas: &HashSet<(SharedString, bool)>,
        cx: &mut App,
    ) {
        self.cache.retain(|key, cached| {
            let keep = valid_formulas.contains(&(key.tex.clone(), key.display_mode));
            if !keep {
                cached.drop_image(cx);
            }
            keep
        });
    }

    pub(crate) fn ensure_and_get(
        &mut self,
        tex: &SharedString,
        display_mode: bool,
        text_color: Hsla,
        font_size_px: f32,
        font_family: &str,
        cx: &mut Context<Markdown>,
    ) -> Option<RenderedMathEntry> {
        let (color_rgba, color_hex) = hsla_to_rgba_and_hex(text_color);
        let font_size_clamped = font_size_px.clamp(8.0, 96.0);
        let font_size_tenths = (font_size_clamped * 10.0).round() as u32;
        let family = if font_family.is_empty() || font_family.starts_with('.') {
            SharedString::from("Times New Roman, Georgia, IBM Plex Sans, serif")
        } else {
            SharedString::from(format!("{font_family}, Times New Roman, Georgia, serif"))
        };

        let key = MathFormulaKey {
            tex: tex.clone(),
            display_mode,
            color_rgba,
            font_size_tenths,
            font_family: family.clone(),
        };

        let cached = self.cache.entry(key).or_insert_with(|| {
            Arc::new(CachedMathFormula::new(
                tex.clone(),
                display_mode,
                color_hex,
                font_size_clamped,
                family,
                cx,
            ))
        });

        cached
            .rendered
            .get()
            .and_then(|result| result.as_ref().ok().cloned())
    }
}

fn hsla_to_rgba_and_hex(color: Hsla) -> (u32, String) {
    let rgba: Rgba = color.into();
    let red = (rgba.r.clamp(0.0, 1.0) * 255.0).round() as u8;
    let green = (rgba.g.clamp(0.0, 1.0) * 255.0).round() as u8;
    let blue = (rgba.b.clamp(0.0, 1.0) * 255.0).round() as u8;
    let alpha = (rgba.a.clamp(0.0, 1.0) * 255.0).round() as u8;
    let packed = u32::from_be_bytes([red, green, blue, alpha]);
    (packed, format!("#{red:02x}{green:02x}{blue:02x}"))
}
