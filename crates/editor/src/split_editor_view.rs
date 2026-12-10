use std::cmp;

use buffer_diff::DiffHunkStatusKind;
use collections::{HashMap, HashSet};
use gpui::{
    AbsoluteLength, AnyElement, App, AvailableSpace, Bounds, Context, DragMoveEvent, Element,
    Entity, GlobalElementId, Hsla, InspectorElementId, IntoElement, LayoutId, Length, MouseButton,
    ParentElement, PathBuilder, Pixels, StatefulInteractiveElement, Styled, TextStyleRefinement,
    Window, div, linear_color_stop, linear_gradient, point, px, size,
};
use multi_buffer::{Anchor, ExcerptBoundaryInfo};
use smallvec::smallvec;
use text::{BufferId, Point};
use theme::ActiveTheme;
use ui::{Tooltip, h_flex, prelude::*, v_flex};

use gpui::ContentMask;

use crate::{
    DisplayRow, Editor, EditorSnapshot, EditorStyle, FILE_HEADER_HEIGHT,
    MULTI_BUFFER_EXCERPT_HEADER_HEIGHT, RowExt, StickyHeaderExcerpt,
    display_map::{Block, ToDisplayPoint},
    element::{EditorElement, SplitSide, header_jump_data, render_buffer_header},
    scroll::ScrollOffset,
    split::SplittableEditor,
};

const SPLIT_RIBBON_WIDTH: Pixels = px(26.0);
const RESTORE_BUTTON_SIZE: Pixels = px(18.0);

#[derive(Debug, Clone)]
struct DraggedSplitHandle;

pub struct SplitEditorState {
    visible_left_ratio: f32,
}

impl SplitEditorState {
    pub fn new(_cx: &mut App) -> Self {
        Self {
            visible_left_ratio: 0.5,
        }
    }

    pub fn left_ratio(&self) -> f32 {
        self.visible_left_ratio
    }

    pub fn right_ratio(&self) -> f32 {
        1.0 - self.visible_left_ratio
    }

    fn on_drag_move(
        &mut self,
        drag_event: &DragMoveEvent<DraggedSplitHandle>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        let drag_position = drag_event.event.position;
        let bounds = drag_event.bounds;
        let bounds_width = bounds.right() - bounds.left();

        let min_ratio = 0.1;
        let max_ratio = 0.9;

        let new_ratio = (drag_position.x - bounds.left()) / bounds_width;
        self.visible_left_ratio = new_ratio.clamp(min_ratio, max_ratio);
    }

    fn on_double_click(&mut self) {
        self.visible_left_ratio = 0.5;
    }
}

#[derive(IntoElement)]
pub struct SplitEditorView {
    splittable_editor: Entity<SplittableEditor>,
    style: EditorStyle,
    split_state: Entity<SplitEditorState>,
}

impl SplitEditorView {
    pub fn new(
        splittable_editor: Entity<SplittableEditor>,
        style: EditorStyle,
        split_state: Entity<SplitEditorState>,
    ) -> Self {
        Self {
            splittable_editor,
            style,
            split_state,
        }
    }
}

struct SplitDiffRibbonElement {
    lhs_editor: Entity<Editor>,
    rhs_editor: Entity<Editor>,
    split_state: Entity<SplitEditorState>,
    style: EditorStyle,
    separator_color: Hsla,
}

impl SplitDiffRibbonElement {
    fn new(
        lhs_editor: Entity<Editor>,
        rhs_editor: Entity<Editor>,
        split_state: Entity<SplitEditorState>,
        style: EditorStyle,
        separator_color: Hsla,
    ) -> Self {
        Self {
            lhs_editor,
            rhs_editor,
            split_state,
            style,
            separator_color,
        }
    }

    fn content_bounds(&self, bounds: Bounds<Pixels>, cx: &App) -> Bounds<Pixels> {
        let horizontal_scrollbar_height =
            (self.lhs_editor.read(cx).last_horizontal_scrollbar_visible()
                || self.rhs_editor.read(cx).last_horizontal_scrollbar_visible())
            .then_some(self.style.scrollbar_width)
            .unwrap_or(Pixels::ZERO);

        Bounds::new(
            bounds.origin,
            size(
                bounds.size.width,
                (bounds.size.height - horizontal_scrollbar_height).max(Pixels::ZERO),
            ),
        )
    }

    fn hunk_y_range(
        row_range: &std::ops::Range<multi_buffer::MultiBufferRow>,
        snapshot: &EditorSnapshot,
        scroll_y: f64,
        origin_y: Pixels,
        line_height: Pixels,
    ) -> (Pixels, Pixels) {
        let start_display = Point::new(row_range.start.0, 0).to_display_point(snapshot);
        let end_display = if row_range.end.0 > row_range.start.0 {
            let last_row = Point::new(row_range.end.0 - 1, 0).to_display_point(snapshot);
            DisplayRow(last_row.row().0 + 1)
        } else {
            start_display.row()
        };
        let top_y = origin_y + Pixels::from((start_display.row().0 as f64 - scroll_y) * f64::from(line_height));
        let bottom_y = origin_y + Pixels::from((end_display.0 as f64 - scroll_y) * f64::from(line_height));
        (top_y, bottom_y)
    }
}

struct RibbonGeometry {
    lhs_top: Pixels,
    lhs_bottom: Pixels,
    rhs_top: Pixels,
    rhs_bottom: Pixels,
    fill_color: Hsla,
    stroke_color: Hsla,
}

struct SplitDiffRibbonPrepaintState {
    content_bounds: Bounds<Pixels>,
    resize_handle: AnyElement,
    ribbons: Vec<RibbonGeometry>,
    restore_buttons: Vec<AnyElement>,
}

impl Element for SplitDiffRibbonElement {
    type RequestLayoutState = ();
    type PrepaintState = SplitDiffRibbonPrepaintState;

    fn id(&self) -> Option<gpui::ElementId> {
        Some("split-resize-container".into())
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = gpui::Style::default();
        style.flex_shrink = 0.0;
        style.size.width = Length::Definite(SPLIT_RIBBON_WIDTH.into());
        style.size.height = Length::Definite(DefiniteLength::Fraction(1.0));
        let layout_id = window.request_layout(style, [], cx);
        (layout_id, ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let state_for_click = self.split_state.clone();
        let mut resize_handle = div()
            .id("split-resize-handle")
            .size_full()
            .cursor_col_resize()
            .block_mouse_except_scroll()
            .on_click(move |event, _, cx| {
                if event.click_count() >= 2 {
                    state_for_click.update(cx, |state, _| {
                        state.on_double_click();
                    });
                }
                cx.stop_propagation();
            })
            .on_drag(DraggedSplitHandle, |_, _, _, cx| cx.new(|_| gpui::Empty))
            .into_any_element();
        resize_handle.prepaint_as_root(
            bounds.origin,
            size(
                AvailableSpace::Definite(bounds.size.width),
                AvailableSpace::Definite(bounds.size.height),
            ),
            window,
            cx,
        );

        let content_bounds = self.content_bounds(bounds, cx);
        if content_bounds.size.width <= px(0.) || content_bounds.size.height <= px(0.) {
            return SplitDiffRibbonPrepaintState {
                content_bounds,
                resize_handle,
                ribbons: Vec::new(),
                restore_buttons: Vec::new(),
            };
        }

        let text_style = TextStyleRefinement {
            font_size: Some(self.style.text.font_size),
            line_height: Some(self.style.text.line_height),
            ..Default::default()
        };

        let (ribbons, restore_buttons) = window.with_text_style(Some(text_style), |window| {
            let line_height = window.line_height();
            let lhs_snapshot = self
                .lhs_editor
                .update(cx, |editor, cx| editor.snapshot(window, cx));
            let rhs_snapshot = self
                .rhs_editor
                .update(cx, |editor, cx| editor.snapshot(window, cx));
            let lhs_scroll_y = lhs_snapshot.scroll_position().y;
            let rhs_scroll_y = rhs_snapshot.scroll_position().y;

            let can_edit_rhs = !self.rhs_editor.read(cx).read_only(cx);
            let created_color = cx.theme().status().created;
            let deleted_color = cx.theme().status().deleted;
            let modified_color = cx.theme().status().modified;
            let colors = cx.theme().colors();
            let hover_bg = colors.ghost_element_hover;
            let text_muted = colors.text_muted;
            let text_default = colors.text;
            let surface_bg = colors.editor_background.opacity(0.92);
            let border_color = colors.border_variant;

            let clip_margin = line_height * 4.0;
            let visible_top = content_bounds.top() - clip_margin;
            let visible_bottom = content_bounds.bottom() + clip_margin;

            let mut ribbons = Vec::new();
            let mut restore_buttons = Vec::new();

            let lhs_hunks: Vec<_> = lhs_snapshot.buffer_snapshot().diff_hunks().collect();
            let rhs_hunks: Vec<_> = rhs_snapshot.buffer_snapshot().diff_hunks().collect();

            for (hunk_index, (lhs_hunk, rhs_hunk)) in
                lhs_hunks.iter().zip(rhs_hunks.iter()).enumerate()
            {
                let (lhs_top, lhs_bottom) = Self::hunk_y_range(
                    &lhs_hunk.row_range,
                    &lhs_snapshot,
                    lhs_scroll_y,
                    content_bounds.origin.y,
                    line_height,
                );
                let (rhs_top, rhs_bottom) = Self::hunk_y_range(
                    &rhs_hunk.row_range,
                    &rhs_snapshot,
                    rhs_scroll_y,
                    content_bounds.origin.y,
                    line_height,
                );

                if lhs_bottom.max(rhs_bottom) < visible_top
                    || lhs_top.min(rhs_top) > visible_bottom
                {
                    continue;
                }

                let base_color = match rhs_hunk.status.kind {
                    DiffHunkStatusKind::Added => created_color,
                    DiffHunkStatusKind::Deleted => deleted_color,
                    DiffHunkStatusKind::Modified => modified_color,
                };
                ribbons.push(RibbonGeometry {
                    lhs_top,
                    lhs_bottom,
                    rhs_top,
                    rhs_bottom,
                    fill_color: base_color.opacity(0.22),
                    stroke_color: base_color.opacity(0.55),
                });

                let hunk_restorable = can_edit_rhs
                    && self
                        .rhs_editor
                        .read(cx)
                        .buffer()
                        .read(cx)
                        .diff_for(rhs_hunk.buffer_id)
                        .and_then(|diff| diff.read(cx).operations())
                        .is_some_and(|operations| operations.supports_restore());

                if hunk_restorable {
                    let lhs_mid = (lhs_top + lhs_bottom.max(lhs_top + px(2.))) * 0.5;
                    let rhs_mid = (rhs_top + rhs_bottom.max(rhs_top + px(2.))) * 0.5;
                    let button_center_y = (lhs_mid + rhs_mid) * 0.5;
                    if button_center_y >= content_bounds.top()
                        && button_center_y <= content_bounds.bottom()
                    {
                        let rhs_editor = self.rhs_editor.clone();
                        let restore_range = Point::new(rhs_hunk.row_range.start.0, 0)
                            ..Point::new(rhs_hunk.row_range.end.0, 0);
                        let mut button = div()
                            .id(("split-diff-restore-hunk", hunk_index))
                            .debug_selector(move || {
                                format!("split-diff-restore-hunk-{hunk_index}")
                            })
                            .w(RESTORE_BUTTON_SIZE)
                            .h(RESTORE_BUTTON_SIZE)
                            .rounded_sm()
                            .border_1()
                            .border_color(border_color.opacity(0.75))
                            .bg(surface_bg)
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_xs()
                            .text_color(text_muted)
                            .hover(move |style| style.bg(hover_bg).text_color(text_default))
                            .tooltip(Tooltip::text("Restore Hunk"))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation();
                            })
                            .on_click(move |_, window, cx| {
                                cx.stop_propagation();
                                rhs_editor.update(cx, |editor, cx| {
                                    editor.restore_hunks_in_ranges(
                                        vec![restore_range.clone()],
                                        window,
                                        cx,
                                    );
                                });
                            })
                            .child("»")
                            .into_any_element();

                        let button_origin = point(
                            bounds.center().x - RESTORE_BUTTON_SIZE * 0.5,
                            button_center_y - RESTORE_BUTTON_SIZE * 0.5,
                        );
                        window.with_content_mask(
                            Some(ContentMask {
                                bounds: content_bounds,
                            }),
                            |window| {
                                button.prepaint_as_root(
                                    button_origin,
                                    size(
                                        AvailableSpace::Definite(RESTORE_BUTTON_SIZE),
                                        AvailableSpace::Definite(RESTORE_BUTTON_SIZE),
                                    ),
                                    window,
                                    cx,
                                );
                            },
                        );
                        restore_buttons.push(button);
                    }
                }
            }

            (ribbons, restore_buttons)
        });

        SplitDiffRibbonPrepaintState {
            content_bounds,
            resize_handle,
            ribbons,
            restore_buttons,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let bg_color = cx.theme().colors().editor_background;
        let border_color = self.separator_color.opacity(0.6);

        // Background strip with subtle left/right separator hairlines.
        window.paint_quad(gpui::quad(
            bounds,
            px(0.),
            bg_color,
            gpui::Edges {
                top: px(0.),
                right: px(1.),
                bottom: px(0.),
                left: px(1.),
            },
            border_color,
            gpui::BorderStyle::default(),
        ));

        prepaint.resize_handle.paint(window, cx);

        let left_x = bounds.left();
        let right_x = bounds.right();
        let mid_x = bounds.center().x;

        window.with_content_mask(
            Some(ContentMask {
                bounds: prepaint.content_bounds,
            }),
            |window| {
                for ribbon in &prepaint.ribbons {
                    let lhs_top = ribbon.lhs_top;
                    let lhs_bottom = ribbon.lhs_bottom.max(lhs_top + px(2.));
                    let rhs_top = ribbon.rhs_top;
                    let rhs_bottom = ribbon.rhs_bottom.max(rhs_top + px(2.));

                    let mut fill_builder = PathBuilder::fill();
                    fill_builder.move_to(point(left_x, lhs_top));
                    fill_builder.cubic_bezier_to(
                        point(right_x, rhs_top),
                        point(mid_x, lhs_top),
                        point(mid_x, rhs_top),
                    );
                    fill_builder.line_to(point(right_x, rhs_bottom));
                    fill_builder.cubic_bezier_to(
                        point(left_x, lhs_bottom),
                        point(mid_x, rhs_bottom),
                        point(mid_x, lhs_bottom),
                    );
                    fill_builder.close();
                    if let Ok(path) = fill_builder.build() {
                        window.paint_path(path, ribbon.fill_color);
                    }

                    let mut top_stroke = PathBuilder::stroke(px(1.));
                    top_stroke.move_to(point(left_x, lhs_top));
                    top_stroke.cubic_bezier_to(
                        point(right_x, rhs_top),
                        point(mid_x, lhs_top),
                        point(mid_x, rhs_top),
                    );
                    if let Ok(path) = top_stroke.build() {
                        window.paint_path(path, ribbon.stroke_color);
                    }

                    let mut bottom_stroke = PathBuilder::stroke(px(1.));
                    bottom_stroke.move_to(point(left_x, lhs_bottom));
                    bottom_stroke.cubic_bezier_to(
                        point(right_x, rhs_bottom),
                        point(mid_x, lhs_bottom),
                        point(mid_x, rhs_bottom),
                    );
                    if let Ok(path) = bottom_stroke.build() {
                        window.paint_path(path, ribbon.stroke_color);
                    }
                }

                for button in &mut prepaint.restore_buttons {
                    button.paint(window, cx);
                }
            },
        );
    }
}

impl RenderOnce for SplitEditorView {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let splittable_editor = self.splittable_editor.read(cx);

        assert!(
            splittable_editor.lhs_editor().is_some(),
            "`SplitEditorView` requires `SplittableEditor` to be in split mode"
        );

        let lhs_editor = splittable_editor.lhs_editor().unwrap().clone();
        let rhs_editor = splittable_editor.rhs_editor().clone();

        let mut lhs = EditorElement::new(&lhs_editor, self.style.clone());
        let mut rhs = EditorElement::new(&rhs_editor, self.style.clone());

        lhs.set_split_side(SplitSide::Left);
        rhs.set_split_side(SplitSide::Right);

        let left_ratio = self.split_state.read(cx).left_ratio();
        let right_ratio = self.split_state.read(cx).right_ratio();

        let separator_color = cx.theme().colors().border_variant;

        let ribbon = SplitDiffRibbonElement::new(
            lhs_editor.clone(),
            rhs_editor.clone(),
            self.split_state.clone(),
            self.style.clone(),
            separator_color,
        );

        let state_for_drag = self.split_state.downgrade();

        let buffer_headers = SplitBufferHeadersElement::new(
            lhs_editor.clone(),
            rhs_editor.clone(),
            self.style.clone(),
        );

        let lhs_editor_for_order = lhs_editor;
        let rhs_editor_for_order = rhs_editor;

        div()
            .id("split-editor-view-container")
            .size_full()
            .relative()
            .child(
                h_flex()
                    .with_dynamic_prepaint_order(move |_window, cx| {
                        let lhs_needs = lhs_editor_for_order.read(cx).has_autoscroll_request();
                        let rhs_needs = rhs_editor_for_order.read(cx).has_autoscroll_request();
                        match (lhs_needs, rhs_needs) {
                            (false, true) => smallvec![2, 0, 1],
                            _ => smallvec![0, 2, 1],
                        }
                    })
                    .id("split-editor-view")
                    .size_full()
                    .on_drag_move::<DraggedSplitHandle>(move |event, window, cx| {
                        state_for_drag
                            .update(cx, |state, cx| {
                                state.on_drag_move(event, window, cx);
                            })
                            .ok();
                    })
                    // Registering a drop target ends the drag here; the ratio was
                    // already applied while dragging.
                    .on_drop::<DraggedSplitHandle>(|_, _, _| {})
                    .child(
                        div()
                            .id("split-editor-left")
                            .flex_shrink_1()
                            .min_w_0()
                            .h_full()
                            .flex_basis(DefiniteLength::Fraction(left_ratio))
                            .overflow_hidden()
                            .child(lhs),
                    )
                    .child(ribbon)
                    .child(
                        div()
                            .id("split-editor-right")
                            .flex_shrink_1()
                            .min_w_0()
                            .h_full()
                            .flex_basis(DefiniteLength::Fraction(right_ratio))
                            .overflow_hidden()
                            .child(rhs),
                    ),
            )
            .child(buffer_headers)
    }
}

struct SplitBufferHeadersElement {
    lhs_editor: Entity<Editor>,
    rhs_editor: Entity<Editor>,
    style: EditorStyle,
}

impl SplitBufferHeadersElement {
    fn new(lhs_editor: Entity<Editor>, rhs_editor: Entity<Editor>, style: EditorStyle) -> Self {
        Self {
            lhs_editor,
            rhs_editor,
            style,
        }
    }
}

struct BufferHeaderLayout {
    element: AnyElement,
}

struct SplitBufferHeadersPrepaintState {
    content_bounds: Bounds<Pixels>,
    sticky_header: Option<AnyElement>,
    non_sticky_headers: Vec<BufferHeaderLayout>,
}

impl Element for SplitBufferHeadersElement {
    type RequestLayoutState = ();
    type PrepaintState = SplitBufferHeadersPrepaintState;

    fn id(&self) -> Option<gpui::ElementId> {
        Some("split-buffer-headers".into())
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        _cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = gpui::Style::default();
        style.position = gpui::Position::Absolute;
        style.inset.top = DefiniteLength::Fraction(0.0).into();
        style.inset.left = DefiniteLength::Fraction(0.0).into();
        style.size.width = Length::Definite(DefiniteLength::Fraction(1.0));
        style.size.height = Length::Definite(DefiniteLength::Fraction(1.0));
        let layout_id = window.request_layout(style, [], _cx);
        (layout_id, ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        if bounds.size.width <= px(0.) || bounds.size.height <= px(0.) {
            return SplitBufferHeadersPrepaintState {
                content_bounds: bounds,
                sticky_header: None,
                non_sticky_headers: Vec::new(),
            };
        }

        let rem_size = self.rem_size();
        let text_style = TextStyleRefinement {
            font_size: Some(self.style.text.font_size),
            line_height: Some(self.style.text.line_height),
            ..Default::default()
        };

        window.with_rem_size(rem_size, |window| {
            window.with_text_style(Some(text_style), |window| {
                Self::prepaint_inner(self, bounds, window, cx)
            })
        })
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let rem_size = self.rem_size();
        let text_style = TextStyleRefinement {
            font_size: Some(self.style.text.font_size),
            line_height: Some(self.style.text.line_height),
            ..Default::default()
        };

        window.with_rem_size(rem_size, |window| {
            window.with_text_style(Some(text_style), |window| {
                window.with_content_mask(
                    Some(ContentMask {
                        bounds: prepaint.content_bounds,
                    }),
                    |window| {
                        for header_layout in &mut prepaint.non_sticky_headers {
                            header_layout.element.paint(window, cx);
                        }

                        if let Some(mut sticky_header) = prepaint.sticky_header.take() {
                            sticky_header.paint(window, cx);
                        }
                    },
                );
            });
        });
    }
}

impl SplitBufferHeadersElement {
    fn rem_size(&self) -> Option<Pixels> {
        match self.style.text.font_size {
            AbsoluteLength::Pixels(pixels) => {
                let rem_size_scale = {
                    let default_font_size_scale = 14. / ui::BASE_REM_SIZE_IN_PX;
                    let default_font_size_delta = 1. - default_font_size_scale;
                    1. + default_font_size_delta
                };

                Some(pixels * rem_size_scale)
            }
            AbsoluteLength::Rems(rems) => Some(rems.to_pixels(ui::BASE_REM_SIZE_IN_PX.into())),
        }
    }

    fn prepaint_inner(
        &mut self,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) -> SplitBufferHeadersPrepaintState {
        let line_height = window.line_height();

        let snapshot = self
            .rhs_editor
            .update(cx, |editor, cx| editor.snapshot(window, cx));
        let scroll_position = snapshot.scroll_position();

        // Compute right margin to avoid overlapping the scrollbar
        let content_bounds = self.content_bounds(bounds, cx);
        let available_width = (content_bounds.size.width
            - self.rhs_editor.read(cx).last_right_margin())
        .max(Pixels::ZERO);

        let visible_height_in_lines = content_bounds.size.height / line_height;
        let max_row = snapshot.max_point().row();
        let start_row = cmp::min(DisplayRow(scroll_position.y.floor() as u32), max_row);
        let end_row = cmp::min(
            (scroll_position.y + visible_height_in_lines as f64).ceil() as u32,
            max_row.next_row().0,
        );
        let end_row = DisplayRow(end_row);

        let (selected_buffer_ids, latest_selection_anchors) =
            self.compute_selection_info(&snapshot, cx);

        let sticky_header = if snapshot.buffer_snapshot().show_headers() {
            snapshot
                .sticky_header_excerpt(scroll_position.y)
                .map(|sticky_excerpt| {
                    self.build_sticky_header(
                        sticky_excerpt,
                        &snapshot,
                        scroll_position,
                        content_bounds,
                        available_width,
                        line_height,
                        &selected_buffer_ids,
                        &latest_selection_anchors,
                        start_row,
                        end_row,
                        window,
                        cx,
                    )
                })
        } else {
            None
        };

        let sticky_header_excerpt_id = snapshot
            .sticky_header_excerpt(scroll_position.y)
            .map(|e| e.excerpt);

        let non_sticky_headers = self.build_non_sticky_headers(
            &snapshot,
            scroll_position,
            content_bounds,
            available_width,
            line_height,
            start_row,
            end_row,
            &selected_buffer_ids,
            &latest_selection_anchors,
            sticky_header_excerpt_id,
            window,
            cx,
        );

        SplitBufferHeadersPrepaintState {
            content_bounds,
            sticky_header,
            non_sticky_headers,
        }
    }

    fn content_bounds(&self, bounds: Bounds<Pixels>, cx: &App) -> Bounds<Pixels> {
        // Left hand side and right hand side horizontal scrollbars are
        // independent, so we clip the bottom if either is visible.
        let horizontal_scrollbar_height =
            (self.lhs_editor.read(cx).last_horizontal_scrollbar_visible()
                || self.rhs_editor.read(cx).last_horizontal_scrollbar_visible())
            .then_some(self.style.scrollbar_width)
            .unwrap_or(Pixels::ZERO);

        Bounds::new(
            bounds.origin,
            size(
                bounds.size.width,
                (bounds.size.height - horizontal_scrollbar_height).max(Pixels::ZERO),
            ),
        )
    }

    fn compute_selection_info(
        &self,
        snapshot: &EditorSnapshot,
        cx: &App,
    ) -> (HashSet<BufferId>, HashMap<BufferId, Anchor>) {
        let editor = self.rhs_editor.read(cx);
        let all_selections = editor
            .selections
            .all::<crate::Point>(&snapshot.display_snapshot);
        let all_anchor_selections = editor.selections.all_anchors(&snapshot.display_snapshot);

        let mut selected_buffer_ids = HashSet::default();
        for selection in &all_selections {
            for buffer_id in snapshot
                .buffer_snapshot()
                .buffer_ids_for_range(selection.range())
            {
                selected_buffer_ids.insert(buffer_id);
            }
        }

        let mut anchors_by_buffer: HashMap<BufferId, (usize, Anchor)> = HashMap::default();
        for selection in all_anchor_selections.iter() {
            let head = selection.head();
            if let Some((text_anchor, _)) = snapshot.buffer_snapshot().anchor_to_buffer_anchor(head)
            {
                anchors_by_buffer
                    .entry(text_anchor.buffer_id)
                    .and_modify(|(latest_id, latest_anchor)| {
                        if selection.id > *latest_id {
                            *latest_id = selection.id;
                            *latest_anchor = head;
                        }
                    })
                    .or_insert((selection.id, head));
            }
        }
        let latest_selection_anchors = anchors_by_buffer
            .into_iter()
            .map(|(buffer_id, (_, anchor))| (buffer_id, anchor))
            .collect();

        (selected_buffer_ids, latest_selection_anchors)
    }

    fn build_sticky_header(
        &self,
        StickyHeaderExcerpt { excerpt }: StickyHeaderExcerpt<'_>,
        snapshot: &EditorSnapshot,
        scroll_position: gpui::Point<ScrollOffset>,
        bounds: Bounds<Pixels>,
        available_width: Pixels,
        line_height: Pixels,
        selected_buffer_ids: &HashSet<BufferId>,
        latest_selection_anchors: &HashMap<BufferId, Anchor>,
        start_row: DisplayRow,
        end_row: DisplayRow,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let jump_data = header_jump_data(
            snapshot,
            DisplayRow(scroll_position.y as u32),
            FILE_HEADER_HEIGHT + MULTI_BUFFER_EXCERPT_HEADER_HEIGHT,
            excerpt,
            latest_selection_anchors,
        );

        let editor_bg_color = cx.theme().colors().editor_background;
        let selected = selected_buffer_ids.contains(&excerpt.buffer_id());

        let mut header = v_flex()
            .id("sticky-buffer-header")
            .w(available_width)
            .relative()
            .child(
                div()
                    .w(available_width)
                    .h(FILE_HEADER_HEIGHT as f32 * line_height)
                    .bg(linear_gradient(
                        0.,
                        linear_color_stop(editor_bg_color.opacity(0.), 0.),
                        linear_color_stop(editor_bg_color, 0.6),
                    ))
                    .absolute()
                    .top_0(),
            )
            .child(
                render_buffer_header(
                    &self.rhs_editor,
                    excerpt,
                    false,
                    selected,
                    true,
                    jump_data,
                    window,
                    cx,
                )
                .into_any_element(),
            )
            .into_any_element();

        let mut origin = bounds.origin;

        for (block_row, block) in snapshot.blocks_in_range(start_row..end_row) {
            if !block.is_buffer_header() {
                continue;
            }

            if block_row.0 <= scroll_position.y as u32 {
                continue;
            }

            let max_row = block_row.0.saturating_sub(FILE_HEADER_HEIGHT);
            let offset = scroll_position.y - max_row as f64;

            if offset > 0.0 {
                origin.y -= Pixels::from(offset * f64::from(line_height));
            }
            break;
        }

        let available_size = size(
            AvailableSpace::Definite(available_width),
            AvailableSpace::MinContent,
        );

        Self::prepaint_header(&mut header, origin, available_size, bounds, window, cx);

        header
    }

    fn build_non_sticky_headers(
        &self,
        snapshot: &EditorSnapshot,
        scroll_position: gpui::Point<ScrollOffset>,
        bounds: Bounds<Pixels>,
        available_width: Pixels,
        line_height: Pixels,
        start_row: DisplayRow,
        end_row: DisplayRow,
        selected_buffer_ids: &HashSet<BufferId>,
        latest_selection_anchors: &HashMap<BufferId, Anchor>,
        sticky_header: Option<&ExcerptBoundaryInfo>,
        window: &mut Window,
        cx: &mut App,
    ) -> Vec<BufferHeaderLayout> {
        let mut headers = Vec::new();

        for (block_row, block) in snapshot.blocks_in_range(start_row..end_row) {
            let (excerpt, is_folded) = match block {
                Block::BufferHeader { excerpt, .. } => {
                    if sticky_header == Some(excerpt) {
                        continue;
                    }
                    (excerpt, false)
                }
                Block::FoldedBuffer { first_excerpt, .. } => (first_excerpt, true),
                // ExcerptBoundary is just a separator line, not a buffer header
                Block::ExcerptBoundary { .. } | Block::Custom(_) | Block::Spacer { .. } => continue,
            };

            let selected = selected_buffer_ids.contains(&excerpt.buffer_id());
            let jump_data = header_jump_data(
                snapshot,
                block_row,
                block.height(),
                excerpt,
                latest_selection_anchors,
            );

            let mut header = render_buffer_header(
                &self.rhs_editor,
                excerpt,
                is_folded,
                selected,
                false,
                jump_data,
                window,
                cx,
            )
            .into_any_element();

            let y_offset = (block_row.0 as f64 - scroll_position.y) * f64::from(line_height);
            let origin = point(bounds.origin.x, bounds.origin.y + Pixels::from(y_offset));

            let available_size = size(
                AvailableSpace::Definite(available_width),
                AvailableSpace::MinContent,
            );

            Self::prepaint_header(&mut header, origin, available_size, bounds, window, cx);

            headers.push(BufferHeaderLayout { element: header });
        }

        headers
    }

    fn prepaint_header(
        header: &mut AnyElement,
        origin: gpui::Point<Pixels>,
        available_size: gpui::Size<AvailableSpace>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) {
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            header.prepaint_as_root(origin, available_size, window, cx);
        });
    }
}
