//! Pure-Rust LaTeX math typesetting to raster-safe SVG for GPUI.

mod layout;
mod parser;
mod svg;
mod symbols;

use anyhow::Result;
use gpui::SvgRenderer;

#[derive(Debug, Clone)]
pub struct MathRenderOptions {
    pub font_size_px: f32,
    pub color_hex: String,
    pub display_mode: bool,
    pub font_family: String,
}

impl Default for MathRenderOptions {
    fn default() -> Self {
        Self {
            font_size_px: 16.0,
            color_hex: "#0f172a".to_string(),
            display_mode: false,
            font_family: "IBM Plex Sans".to_string(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct RenderedMathSvg {
    pub svg: String,
    pub width_px: f32,
    pub height_px: f32,
    pub ascent_px: f32,
    pub descent_px: f32,
}

pub fn render_latex_to_svg(
    tex: &str,
    options: &MathRenderOptions,
    svg_renderer: Option<&SvgRenderer>,
) -> Result<RenderedMathSvg> {
    let mut sanitized;
    let effective_options =
        if options.font_family.is_empty() || options.font_family.starts_with('.') {
            sanitized = options.clone();
            sanitized.font_family = "Times New Roman, Georgia, IBM Plex Sans, serif".to_string();
            &sanitized
        } else {
            options
        };
    let ast = parser::parse_latex(tex);
    let engine = layout::LayoutEngine::new(effective_options, svg_renderer);
    let layout_box = engine.layout_root(&ast);
    Ok(svg::emit_svg(&layout_box, effective_options))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_svg_with_bundled_fonts(svg: &str) -> usvg::Tree {
        let mut options = usvg::Options::default();
        let db = options.fontdb_mut();
        db.load_font_data(
            include_bytes!("../../../assets/fonts/ibm-plex-sans/IBMPlexSans-Regular.ttf").to_vec(),
        );
        db.load_font_data(
            include_bytes!("../../../assets/fonts/ibm-plex-sans/IBMPlexSans-Italic.ttf").to_vec(),
        );
        db.load_font_data(
            include_bytes!("../../../assets/fonts/ibm-plex-sans/IBMPlexSans-SemiBold.ttf").to_vec(),
        );
        db.set_sans_serif_family("IBM Plex Sans");
        usvg::Tree::from_str(svg, &options).expect("rendered math SVG should parse cleanly")
    }

    fn count_nodes(group: &usvg::Group) -> (usize, usize) {
        let mut texts = 0usize;
        let mut paths = 0usize;
        for node in group.children() {
            match node {
                usvg::Node::Group(inner) => {
                    let (inner_texts, inner_paths) = count_nodes(inner);
                    texts += inner_texts;
                    paths += inner_paths;
                }
                usvg::Node::Text(_) => texts += 1,
                usvg::Node::Path(_) => paths += 1,
                usvg::Node::Image(_) => {}
            }
        }
        (texts, paths)
    }

    #[test]
    fn renders_quadratic_formula_to_valid_svg() {
        let options = MathRenderOptions {
            display_mode: true,
            ..Default::default()
        };
        let rendered = render_latex_to_svg(
            r"x = \frac{-b \pm \sqrt{b^2 - 4ac}}{2a}",
            &options,
            None,
        )
        .expect("quadratic formula should render");

        assert!(rendered.width_px > 40.0);
        assert!(rendered.height_px > 24.0);
        assert!(rendered.svg.contains("±"));
        let tree = parse_svg_with_bundled_fonts(&rendered.svg);
        let (texts, paths) = count_nodes(tree.root());
        assert!(texts >= 5, "expected text nodes in quadratic formula, got {texts}");
        assert!(paths >= 2, "expected fraction bar & sqrt radical paths, got {paths}");
    }

    #[test]
    fn renders_integral_and_summation_with_limits() {
        let options = MathRenderOptions {
            display_mode: true,
            ..Default::default()
        };
        let integral = render_latex_to_svg(
            r"\int_0^\infty e^{-x^2}\,dx = \frac{\sqrt{\pi}}{2}",
            &options,
            None,
        )
        .expect("integral should render");
        assert!(integral.svg.contains("∫"));
        assert!(integral.svg.contains("∞"));
        assert!(integral.svg.contains("π"));
        parse_svg_with_bundled_fonts(&integral.svg);

        let summation = render_latex_to_svg(
            r"\sum_{k=1}^{n} k^2 = \frac{n(n+1)(2n+1)}{6}",
            &options,
            None,
        )
        .expect("summation should render");
        assert!(summation.svg.contains("∑"));
        assert!(summation.height_px > options.font_size_px * 2.0);
        parse_svg_with_bundled_fonts(&summation.svg);
    }

    #[test]
    fn renders_matrices_and_cases_with_stretchy_delimiters() {
        let options = MathRenderOptions {
            display_mode: true,
            ..Default::default()
        };
        let matrix = render_latex_to_svg(
            r"\begin{pmatrix} a & b \\ c & d \end{pmatrix}",
            &options,
            None,
        )
        .expect("pmatrix should render");
        let tree = parse_svg_with_bundled_fonts(&matrix.svg);
        let (texts, paths) = count_nodes(tree.root());
        assert!(texts >= 4, "expected 4 matrix entries, got {texts}");
        assert!(paths >= 2, "expected left and right stretchy parens, got {paths}");

        let cases = render_latex_to_svg(
            r"f(x) = \begin{cases} x^2 & x \ge 0 \\ -x & x < 0 \end{cases}",
            &options,
            None,
        )
        .expect("cases should render");
        assert!(cases.svg.contains("≥"));
        parse_svg_with_bundled_fonts(&cases.svg);
    }

    #[test]
    fn renders_cjk_text_and_greek_symbols() {
        let options = MathRenderOptions::default();
        let rendered = render_latex_to_svg(
            r"\text{中文标签} + \alpha_1 \in \mathbb{R}",
            &options,
            None,
        )
        .expect("CJK text formula should render");
        assert!(rendered.svg.contains("中文标签"));
        assert!(rendered.svg.contains("α"));
        assert!(rendered.svg.contains("∈"));
        assert!(rendered.svg.contains("ℝ"));
        parse_svg_with_bundled_fonts(&rendered.svg);
    }

    #[test]
    fn malformed_and_deeply_nested_tex_never_panics() {
        let options = MathRenderOptions::default();
        let deeply_nested = format!("{}{}{}", "{".repeat(120), "x", "}".repeat(120));
        for input in [
            r"\frac{1}{",
            r"\left( x + y",
            r"\sqrt[3]{",
            r"\begin{pmatrix} a & b",
            r"a^^b__c",
            "",
            &deeply_nested,
        ] {
            let rendered = render_latex_to_svg(input, &options, None)
                .expect("malformed TeX should gracefully produce SVG");
            parse_svg_with_bundled_fonts(&rendered.svg);
        }
    }
}
