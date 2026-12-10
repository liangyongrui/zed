use std::mem;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use file_icons::FileIcons;
use gpui::{
    App, Context, CursorStyle, Entity, EventEmitter, FocusHandle, Focusable, IntoElement,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, PinchEvent, Pixels,
    Point, Render, RenderImage, ScrollDelta, ScrollEvent, Styled, Subscription, Task, WeakEntity,
    Window, checkerboard, div, img, px,
};
use language::{Buffer, BufferEvent};
use multi_buffer::MultiBuffer;
use project::ProjectPath;
use ui::{Icon, IconButton, IconName, IconSize, Label, LabelSize, Tab, Tooltip, h_flex, prelude::*, v_flex};
use workspace::item::Item;
use workspace::notifications::NotifyResultExt;
use workspace::{Pane, Workspace};

use crate::{OpenFollowingPreview, OpenPreview, OpenPreviewToTheSide};

const MIN_SVG_ZOOM: f32 = 0.1;
const MAX_SVG_ZOOM: f32 = 10.0;
const SVG_ZOOM_STEP: f32 = 1.2;

pub struct SvgPreviewView {
    focus_handle: FocusHandle,
    buffer: Option<Entity<Buffer>>,
    current_svg: Option<Result<Arc<RenderImage>, SharedString>>,
    zoom_level: f32,
    rendered_scale: f32,
    pan_offset: Point<Pixels>,
    last_mouse_position: Option<Point<Pixels>>,
    show_checkerboard: bool,
    _refresh: Task<()>,
    _buffer_subscription: Option<Subscription>,
    _workspace_subscription: Option<Subscription>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SvgPreviewMode {
    /// The preview will always show the contents of the provided editor.
    Default,
    /// The preview will "follow" the last active editor of an SVG file.
    Follow,
}

impl SvgPreviewView {
    pub fn new(
        mode: SvgPreviewMode,
        active_buffer: Entity<MultiBuffer>,
        workspace_handle: WeakEntity<Workspace>,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) -> Entity<Self> {
        cx.new(|cx| {
            let workspace_subscription = if mode == SvgPreviewMode::Follow
                && let Some(workspace) = workspace_handle.upgrade()
            {
                Some(Self::subscribe_to_workspace(workspace, window, cx))
            } else {
                None
            };

            let buffer = active_buffer.read_with(cx, |buffer, _cx| buffer.as_singleton());

            let subscription = buffer
                .as_ref()
                .map(|buffer| Self::create_buffer_subscription(buffer, window, cx));

            let mut this = Self {
                focus_handle: cx.focus_handle(),
                buffer,
                current_svg: None,
                zoom_level: 1.0,
                rendered_scale: 1.0,
                pan_offset: Point::default(),
                last_mouse_position: None,
                show_checkerboard: true,
                _buffer_subscription: subscription,
                _workspace_subscription: workspace_subscription,
                _refresh: Task::ready(()),
            };
            this.render_image(false, window, cx);

            this
        })
    }

    fn subscribe_to_workspace(
        workspace: Entity<Workspace>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Subscription {
        cx.subscribe_in(
            &workspace,
            window,
            move |this: &mut SvgPreviewView, workspace, event: &workspace::Event, window, cx| {
                if let workspace::Event::ActiveItemChanged = event {
                    let workspace = workspace.read(cx);
                    if let Some(active_item) = workspace.active_item(cx)
                        && let Some(buffer) = active_item.downcast::<MultiBuffer>()
                        && Self::is_svg_file(&buffer, cx)
                    {
                        let Some(buffer) = buffer.read(cx).as_singleton() else {
                            return;
                        };
                        if this.buffer.as_ref() != Some(&buffer) {
                            this._buffer_subscription =
                                Some(Self::create_buffer_subscription(&buffer, window, cx));
                            this.buffer = Some(buffer);
                            this.zoom_level = 1.0;
                            this.pan_offset = Point::default();
                            this.render_image(false, window, cx);
                            cx.notify();
                        }
                    } else {
                        this.set_current(None, 1.0, window, cx);
                    }
                }
            },
        )
    }

    fn render_image(&mut self, debounce: bool, window: &Window, cx: &mut Context<Self>) {
        let Some(buffer) = self.buffer.as_ref() else {
            return;
        };
        let target_scale = (self.zoom_level * window.scale_factor().max(1.0)).clamp(1.0, 6.0);
        let renderer = cx.svg_renderer();
        let content = buffer.read(cx).snapshot();

        self._refresh = cx.spawn_in(window, async move |this, cx| {
            if debounce {
                cx.background_executor()
                    .timer(Duration::from_millis(80))
                    .await;
            }
            let result = cx
                .background_spawn(async move {
                    renderer.render_single_frame(content.text().as_bytes(), target_scale)
                })
                .await;

            this.update_in(cx, |view, window, cx| {
                let current = result.map_err(|e| e.to_string().into());
                view.set_current(Some(current), target_scale, window, cx);
            })
            .ok();
        });
    }

    fn set_zoom(&mut self, new_zoom: f32, debounce: bool, window: &Window, cx: &mut Context<Self>) {
        let clamped = new_zoom.clamp(MIN_SVG_ZOOM, MAX_SVG_ZOOM);
        if (clamped - self.zoom_level).abs() < 0.005 {
            return;
        }
        self.zoom_level = clamped;
        self.render_image(debounce, window, cx);
        cx.notify();
    }

    fn reset_view(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.zoom_level = 1.0;
        self.pan_offset = Point::default();
        self.render_image(false, window, cx);
        cx.notify();
    }

    fn handle_scroll_wheel(
        &mut self,
        event: &ScrollEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.modifiers.control || event.modifiers.platform {
            let delta = match event.delta {
                ScrollDelta::Pixels(pixels) => f32::from(pixels.y),
                ScrollDelta::Lines(lines) => lines.y * 20.0,
            };
            let zoom_factor = if delta > 0.0 {
                1.0 + delta.abs() * 0.01
            } else {
                1.0 / (1.0 + delta.abs() * 0.01)
            };
            self.set_zoom(self.zoom_level * zoom_factor, true, window, cx);
            cx.stop_propagation();
        } else {
            let delta = match event.delta {
                ScrollDelta::Pixels(pixels) => pixels,
                ScrollDelta::Lines(lines) => lines.map(|d| px(d * 20.0)),
            };
            self.pan_offset += delta;
            cx.notify();
        }
    }

    fn handle_pinch(&mut self, event: &PinchEvent, window: &mut Window, cx: &mut Context<Self>) {
        let zoom_factor = 1.0 + event.delta;
        if zoom_factor > 0.0 {
            self.set_zoom(self.zoom_level * zoom_factor, true, window, cx);
        }
    }

    fn handle_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.button == MouseButton::Left && event.click_count == 2 {
            self.reset_view(window, cx);
            return;
        }
        if event.button == MouseButton::Left || event.button == MouseButton::Middle {
            self.last_mouse_position = Some(event.position);
            cx.notify();
        }
    }

    fn handle_mouse_up(
        &mut self,
        _event: &MouseUpEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.last_mouse_position = None;
        cx.notify();
    }

    fn handle_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(last_pos) = self.last_mouse_position {
            self.pan_offset += event.position - last_pos;
            self.last_mouse_position = Some(event.position);
            cx.notify();
        }
    }

    pub fn open_for_project_path(
        project_path: ProjectPath,
        workspace: &mut Workspace,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) {
        let open_buffer = workspace
            .project()
            .update(cx, |project, cx| project.open_buffer(project_path, cx));

        cx.spawn_in(window, async move |workspace, cx| {
            let Some(buffer) = open_buffer
                .await
                .notify_workspace_async_err(workspace.clone(), cx)
            else {
                return;
            };

            workspace
                .update_in(cx, |workspace, window, cx| {
                    let buffer = cx.new(|cx| MultiBuffer::singleton(buffer, cx));
                    let pane = workspace.active_pane().clone();
                    Self::open_preview_in_pane(workspace, buffer, pane, window, cx);
                })
                .ok();
        })
        .detach();
    }

    fn set_current(
        &mut self,
        image: Option<Result<Arc<RenderImage>, SharedString>>,
        rendered_scale: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(Ok(image)) = mem::replace(&mut self.current_svg, image) {
            window.drop_image(image).ok();
        }
        self.rendered_scale = rendered_scale.max(0.1);
        cx.notify();
    }

    fn find_existing_preview_item_idx(
        pane: &Pane,
        buffer: &Entity<MultiBuffer>,
        cx: &App,
    ) -> Option<usize> {
        let buffer_id = buffer.read(cx).as_singleton()?.entity_id();
        pane.items_of_type::<SvgPreviewView>()
            .find(|view| {
                view.read(cx)
                    .buffer
                    .as_ref()
                    .is_some_and(|buffer| buffer.entity_id() == buffer_id)
            })
            .and_then(|view| pane.index_for_item(&view))
    }

    pub fn resolve_active_item_as_svg_buffer(
        workspace: &Workspace,
        cx: &mut Context<Workspace>,
    ) -> Option<Entity<MultiBuffer>> {
        workspace
            .active_item(cx)?
            .act_as::<MultiBuffer>(cx)
            .filter(|buffer| Self::is_svg_file(&buffer, cx))
    }

    fn create_svg_view(
        mode: SvgPreviewMode,
        workspace: &mut Workspace,
        buffer: Entity<MultiBuffer>,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) -> Entity<SvgPreviewView> {
        let workspace_handle = workspace.weak_handle();
        SvgPreviewView::new(mode, buffer, workspace_handle, window, cx)
    }

    fn create_buffer_subscription(
        buffer: &Entity<Buffer>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Subscription {
        cx.subscribe_in(
            buffer,
            window,
            move |this, _buffer, event: &BufferEvent, window, cx| match event {
                BufferEvent::Edited { .. } | BufferEvent::Saved => {
                    this.render_image(false, window, cx);
                }
                _ => {}
            },
        )
    }

    pub fn is_svg_path(path: &Path) -> bool {
        path.extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("svg"))
    }

    pub fn is_svg_file(buffer: &Entity<MultiBuffer>, cx: &App) -> bool {
        buffer
            .read(cx)
            .as_singleton()
            .and_then(|buffer| buffer.read(cx).file())
            .is_some_and(|file| Self::is_svg_path(Path::new(file.file_name(cx))))
    }

    pub fn open_preview_in_pane(
        workspace: &mut Workspace,
        buffer: Entity<MultiBuffer>,
        pane: Entity<Pane>,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) {
        Self::activate_or_add_preview(workspace, buffer, pane, true, window, cx);
    }

    pub fn open_preview_to_the_side_of_pane(
        workspace: &mut Workspace,
        buffer: Entity<MultiBuffer>,
        origin_pane: Entity<Pane>,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) {
        let target_pane = workspace.adjacent_pane_of(&origin_pane, window, cx);
        Self::activate_or_add_preview(workspace, buffer, target_pane, false, window, cx);
    }

    fn activate_or_add_preview(
        workspace: &mut Workspace,
        buffer: Entity<MultiBuffer>,
        pane: Entity<Pane>,
        focus: bool,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) {
        let existing_view_idx = Self::find_existing_preview_item_idx(pane.read(cx), &buffer, cx);
        if let Some(existing_view_idx) = existing_view_idx {
            pane.update(cx, |pane, cx| {
                pane.activate_item(existing_view_idx, focus, focus, window, cx);
            });
        } else {
            let view =
                Self::create_svg_view(SvgPreviewMode::Default, workspace, buffer, window, cx);
            pane.update(cx, |pane, cx| {
                pane.add_item(Box::new(view), focus, focus, None, window, cx)
            });
        }
        cx.notify();
    }

    pub fn register(workspace: &mut Workspace, _window: &mut Window, _cx: &mut Context<Workspace>) {
        workspace.register_action(move |workspace, _: &OpenPreview, window, cx| {
            if let Some(item) = workspace.item_for_action(window, cx)
                && let Some(buffer) = item.act_as::<MultiBuffer>(cx)
                && Self::is_svg_file(&buffer, cx)
                && let Some(pane) = workspace.pane_for_item_id(item.item_id())
            {
                Self::open_preview_in_pane(workspace, buffer, pane, window, cx);
            }
        });

        workspace.register_action(move |workspace, _: &OpenPreviewToTheSide, window, cx| {
            if let Some(buffer) = Self::resolve_active_item_as_svg_buffer(workspace, cx) {
                let pane = workspace.active_pane().clone();
                Self::open_preview_to_the_side_of_pane(workspace, buffer, pane, window, cx);
            }
        });

        workspace.register_action(move |workspace, _: &OpenFollowingPreview, window, cx| {
            if let Some(editor) = Self::resolve_active_item_as_svg_buffer(workspace, cx)
                && Self::is_svg_file(&editor, cx)
            {
                let view =
                    Self::create_svg_view(SvgPreviewMode::Follow, workspace, editor, window, cx);
                workspace.active_pane().update(cx, |pane, cx| {
                    pane.add_item(Box::new(view), true, true, None, window, cx)
                });
                cx.notify();
            }
        });
    }
}

impl Render for SvgPreviewView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors();
        let zoom_pct = format!("{}%", (self.zoom_level * 100.0).round() as i32);
        let is_dragging = self.last_mouse_position.is_some();

        let size_label: SharedString = self
            .current_svg
            .as_ref()
            .and_then(|res| res.as_ref().ok())
            .map(|image| {
                let sz = image.size(0);
                let nat_w = (sz.width.0 as f32 / self.rendered_scale).round() as i32;
                let nat_h = (sz.height.0 as f32 / self.rendered_scale).round() as i32;
                format!("{nat_w} × {nat_h}").into()
            })
            .unwrap_or_default();

        let toolbar = h_flex()
            .w_full()
            .h(Tab::container_height(cx))
            .flex_none()
            .px_3()
            .items_center()
            .justify_between()
            .bg(colors.toolbar_background)
            .border_b_1()
            .border_color(colors.border)
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        Label::new("SVG Preview")
                            .size(LabelSize::Small)
                            .weight(gpui::FontWeight::MEDIUM)
                            .color(Color::Default),
                    )
                    .when(!size_label.is_empty(), |this| {
                        this.child(Label::new(size_label).size(LabelSize::XSmall).color(Color::Muted))
                    }),
            )
            .child(
                h_flex()
                    .gap_1()
                    .items_center()
                    .child(
                        IconButton::new("svg-toggle-checkerboard", IconName::Eye)
                            .icon_size(IconSize::Small)
                            .toggle_state(self.show_checkerboard)
                            .tooltip(Tooltip::text("Toggle Transparency Grid"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_checkerboard = !this.show_checkerboard;
                                cx.notify();
                            })),
                    )
                    .child(
                        IconButton::new("svg-zoom-out", IconName::Dash)
                            .icon_size(IconSize::Small)
                            .tooltip(Tooltip::text("Zoom Out"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.set_zoom(this.zoom_level / SVG_ZOOM_STEP, false, window, cx);
                            })),
                    )
                    .child(
                        div()
                            .id("svg-zoom-reset")
                            .px_1p5()
                            .py_0p5()
                            .rounded_sm()
                            .cursor_pointer()
                            .hover(|s| s.bg(colors.ghost_element_hover))
                            .tooltip(Tooltip::text("Reset Zoom & Center (Double-Click Canvas)"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.reset_view(window, cx);
                            }))
                            .child(
                                Label::new(zoom_pct)
                                    .size(LabelSize::Small)
                                    .color(Color::Default),
                            ),
                    )
                    .child(
                        IconButton::new("svg-zoom-in", IconName::Plus)
                            .icon_size(IconSize::Small)
                            .tooltip(Tooltip::text("Zoom In"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.set_zoom(this.zoom_level * SVG_ZOOM_STEP, false, window, cx);
                            })),
                    ),
            );

        let pan_x = self.pan_offset.x;
        let pan_y = self.pan_offset.y;
        let show_checkerboard = self.show_checkerboard;

        v_flex()
            .id("SvgPreview")
            .key_context("SvgPreview")
            .track_focus(&self.focus_handle(cx))
            .size_full()
            .bg(colors.editor_background)
            .child(toolbar)
            .child(
                div()
                    .id("svg-canvas")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .relative()
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor(if is_dragging {
                        CursorStyle::ClosedHand
                    } else {
                        CursorStyle::OpenHand
                    })
                    .on_scroll(cx.listener(Self::handle_scroll_wheel))
                    .on_pinch(cx.listener(Self::handle_pinch))
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::handle_mouse_down))
                    .on_mouse_down(MouseButton::Middle, cx.listener(Self::handle_mouse_down))
                    .on_mouse_up(MouseButton::Left, cx.listener(Self::handle_mouse_up))
                    .on_mouse_up(MouseButton::Middle, cx.listener(Self::handle_mouse_up))
                    .on_mouse_move(cx.listener(Self::handle_mouse_move))
                    .map(|this| match self.current_svg.clone() {
                        Some(Ok(image)) => {
                            let sz = image.size(0);
                            let natural_w = sz.width.0 as f32 / self.rendered_scale;
                            let natural_h = sz.height.0 as f32 / self.rendered_scale;
                            let display_w = px(natural_w * self.zoom_level);
                            let display_h = px(natural_h * self.zoom_level);
                            let checker_color = colors.border_variant.opacity(0.45);

                            this.child(
                                div()
                                    .relative()
                                    .left(pan_x)
                                    .top(pan_y)
                                    .w(display_w)
                                    .h(display_h)
                                    .rounded_xs()
                                    .overflow_hidden()
                                    .border_1()
                                    .border_color(colors.border_variant)
                                    .when(show_checkerboard, |el| {
                                        el.bg(checkerboard(checker_color, 16.0))
                                    })
                                    .child(
                                        img(image).w(display_w).h(display_h).with_fallback(|| {
                                            h_flex()
                                                .p_4()
                                                .gap_2()
                                                .child(Icon::new(IconName::Warning))
                                                .child("Failed to load SVG image")
                                                .into_any_element()
                                        }),
                                    ),
                            )
                        }
                        Some(Err(e)) => this.child(div().p_4().child(e).into_any_element()),
                        None => this.child(div().p_4().child("No SVG file selected")),
                    }),
            )
    }
}

impl Focusable for SvgPreviewView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EventEmitter<()> for SvgPreviewView {}

impl Item for SvgPreviewView {
    type Event = ();

    fn tab_icon(&self, _window: &Window, cx: &App) -> Option<Icon> {
        self.buffer
            .as_ref()
            .and_then(|buffer| buffer.read(cx).file())
            .and_then(|file| FileIcons::get_icon(file.path().as_std_path(), cx))
            .map(Icon::from_path)
            .or_else(|| Some(Icon::new(IconName::Image)))
    }

    fn tab_content_text(&self, _detail: usize, cx: &App) -> SharedString {
        self.buffer
            .as_ref()
            .and_then(|svg_path| svg_path.read(cx).file())
            .map(|name| format!("Preview {}", name.file_name(cx)).into())
            .unwrap_or_else(|| "SVG Preview".into())
    }

    fn telemetry_event_text(&self) -> Option<&'static str> {
        Some("svg preview: open")
    }

    fn to_item_events(_event: &Self::Event, _f: &mut dyn FnMut(workspace::item::ItemEvent)) {}
}
