use std::fmt::Write as _;

use crate::layout::{DrawItem, LayoutBox};
use crate::{MathRenderOptions, RenderedMathSvg};

pub(crate) fn emit_svg(layout: &LayoutBox, options: &MathRenderOptions) -> RenderedMathSvg {
    let padding_x = if options.display_mode { 6.0 } else { 2.0 };
    let padding_y = 2.0;

    let width_px = (layout.width + padding_x * 2.0).max(4.0);
    let ascent_px = layout.ascent + padding_y;
    let descent_px = layout.descent + padding_y;
    let height_px = (ascent_px + descent_px).max(4.0);

    let baseline_y = ascent_px;
    let color = escape_xml_attr(&options.color_hex);

    let mut svg = String::with_capacity(256 + layout.items.len() * 96);
    let _ = writeln!(
        svg,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width_px:.2}" height="{height_px:.2}" viewBox="0 0 {width_px:.2} {height_px:.2}">"#
    );

    for item in &layout.items {
        match item {
            DrawItem::Text {
                x,
                y,
                text,
                font_size,
                font_family,
                italic,
                bold,
            } => {
                let draw_x = padding_x + x;
                let draw_y = baseline_y + y;
                let family = escape_xml_attr(font_family);
                let style_attr = if *italic {
                    r#" font-style="italic""#
                } else {
                    ""
                };
                let weight_attr = if *bold {
                    r#" font-weight="600""#
                } else {
                    ""
                };
                let escaped_text = escape_xml_text(text);
                let _ = writeln!(
                    svg,
                    r#"  <text x="{draw_x:.2}" y="{draw_y:.2}" fill="{color}" font-family="{family}" font-size="{font_size:.2}px"{style_attr}{weight_attr}>{escaped_text}</text>"#
                );
            }
            DrawItem::Line {
                x1,
                y1,
                x2,
                y2,
                stroke_width,
            } => {
                let draw_x1 = padding_x + x1;
                let draw_y1 = baseline_y + y1;
                let draw_x2 = padding_x + x2;
                let draw_y2 = baseline_y + y2;
                let _ = writeln!(
                    svg,
                    r#"  <line x1="{draw_x1:.2}" y1="{draw_y1:.2}" x2="{draw_x2:.2}" y2="{draw_y2:.2}" stroke="{color}" stroke-width="{stroke_width:.2}" stroke-linecap="round"/>"#
                );
            }
            DrawItem::Path {
                commands,
                stroke_width,
                fill,
            } => {
                let translated = translate_origin(commands, padding_x, baseline_y);
                if *fill {
                    let _ = writeln!(
                        svg,
                        r#"  <path d="{translated}" fill="{color}" stroke="none"/>"#
                    );
                } else {
                    let _ = writeln!(
                        svg,
                        r#"  <path d="{translated}" fill="none" stroke="{color}" stroke-width="{stroke_width:.2}" stroke-linecap="round" stroke-linejoin="round"/>"#
                    );
                }
            }
        }
    }

    svg.push_str("</svg>");

    RenderedMathSvg {
        svg,
        width_px,
        height_px,
        ascent_px,
        descent_px,
    }
}

fn translate_origin(commands: &str, dx: f32, dy: f32) -> String {
    let mut output = String::with_capacity(commands.len() + 16);
    let mut tokens = commands.split_whitespace();
    while let Some(token) = tokens.next() {
        if !output.is_empty() {
            output.push(' ');
        }
        match token {
            "M" | "L" => {
                output.push_str(token);
                if let (Some(x_str), Some(y_str)) = (tokens.next(), tokens.next()) {
                    let x = x_str.parse::<f32>().unwrap_or(0.0) + dx;
                    let y = y_str.parse::<f32>().unwrap_or(0.0) + dy;
                    let _ = write!(output, " {x:.2} {y:.2}");
                }
            }
            "Q" => {
                output.push('Q');
                for _ in 0..2 {
                    if let (Some(x_str), Some(y_str)) = (tokens.next(), tokens.next()) {
                        let x = x_str.parse::<f32>().unwrap_or(0.0) + dx;
                        let y = y_str.parse::<f32>().unwrap_or(0.0) + dy;
                        let _ = write!(output, " {x:.2} {y:.2}");
                    }
                }
            }
            "C" => {
                output.push('C');
                for _ in 0..3 {
                    if let (Some(x_str), Some(y_str)) = (tokens.next(), tokens.next()) {
                        let x = x_str.parse::<f32>().unwrap_or(0.0) + dx;
                        let y = y_str.parse::<f32>().unwrap_or(0.0) + dy;
                        let _ = write!(output, " {x:.2} {y:.2}");
                    }
                }
            }
            other => output.push_str(other),
        }
    }
    output
}

fn escape_xml_text(input: &str) -> String {
    let mut escaped = String::with_capacity(input.len());
    for character in input.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            other => escaped.push(other),
        }
    }
    escaped
}

fn escape_xml_attr(input: &str) -> String {
    let mut escaped = String::with_capacity(input.len());
    for character in input.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            other => escaped.push(other),
        }
    }
    escaped
}
