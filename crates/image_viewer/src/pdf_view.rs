use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context as _, Result, anyhow};
use editor::RevealInFileManager;
use file_icons::FileIcons;
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, ImageSource, IntoElement,
    ParentElement, Render, RenderImage, ScrollDelta, ScrollEvent, ScrollHandle, Styled,
    Task, Window, actions, div, img, point, px,
};
use project::{Project, ProjectEntryId, ProjectPath};
use ui::{
    Icon, IconButton, IconName, IconSize, Label, LabelSize, ScrollAxes, Scrollbars, Tab, Tooltip,
    WithScrollbar, h_flex, prelude::*, v_flex,
};
use workspace::{
    Pane, WorkspaceId,
    invalid_item_view::InvalidItemView,
    item::{Item, ItemBufferKind, ItemEvent, ProjectItem},
};
use util::paths::PathExt as _;

actions!(
    pdf_viewer,
    [
        /// Zoom in the PDF preview.
        ZoomIn,
        /// Zoom out the PDF preview.
        ZoomOut,
        /// Reset PDF zoom to 100%.
        ResetZoom,
        /// Fit PDF pages to view width.
        FitWidth,
        /// Navigate to the next PDF page.
        NextPage,
        /// Navigate to the previous PDF page.
        PrevPage,
    ]
);

const MIN_PDF_ZOOM: f32 = 0.4;
const MAX_PDF_ZOOM: f32 = 4.0;
const PDF_ZOOM_STEP: f32 = 1.15;
const PAGE_GAP_PX: f32 = 16.0;
const CANVAS_PADDING_PX: f32 = 24.0;
const MAX_CACHED_PAGES: usize = 12;
const MAX_PDF_FILE_BYTES: u64 = 256 * 1024 * 1024;
const MAX_RENDER_SIDE: u32 = 4096;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PdfPageSize {
    pub width: f32,
    pub height: f32,
}

#[cfg(target_os = "macos")]
mod platform {
    use std::ffi::c_void;
    use std::sync::{Arc, Mutex};

    use anyhow::{Result, anyhow};
    use gpui::RenderImage;

    use super::{MAX_RENDER_SIDE, PdfPageSize};

    #[repr(C)]
    #[derive(Clone, Copy, Debug)]
    struct CGPoint {
        x: f64,
        y: f64,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Debug)]
    struct CGSize {
        width: f64,
        height: f64,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Debug)]
    struct CGRect {
        origin: CGPoint,
        size: CGSize,
    }

    const K_CG_PDF_CROP_BOX: i32 = 1;
    const K_CG_IMAGE_ALPHA_PREMULTIPLIED_FIRST: u32 = 2;
    const K_CG_BITMAP_BYTE_ORDER_32_LITTLE: u32 = 2 << 12;
    const K_CG_INTERPOLATION_HIGH: i32 = 3;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFDataCreate(allocator: *const c_void, bytes: *const u8, length: isize) -> *mut c_void;
        fn CFRelease(cf: *const c_void);
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGDataProviderCreateWithCFData(data: *const c_void) -> *mut c_void;
        fn CGDataProviderRelease(provider: *mut c_void);
        fn CGPDFDocumentCreateWithProvider(provider: *mut c_void) -> *mut c_void;
        fn CGPDFDocumentRelease(document: *mut c_void);
        fn CGPDFDocumentIsEncrypted(document: *mut c_void) -> bool;
        fn CGPDFDocumentIsUnlocked(document: *mut c_void) -> bool;
        fn CGPDFDocumentGetNumberOfPages(document: *mut c_void) -> usize;
        fn CGPDFDocumentGetPage(document: *mut c_void, page_number: usize) -> *mut c_void;
        fn CGPDFPageGetBoxRect(page: *mut c_void, pdf_box: i32) -> CGRect;
        fn CGPDFPageGetRotationAngle(page: *mut c_void) -> i32;
        fn CGColorSpaceCreateDeviceRGB() -> *mut c_void;
        fn CGColorSpaceRelease(space: *mut c_void);
        fn CGBitmapContextCreate(
            data: *mut c_void,
            width: usize,
            height: usize,
            bits_per_component: usize,
            bytes_per_row: usize,
            space: *mut c_void,
            bitmap_info: u32,
        ) -> *mut c_void;
        fn CGContextSetRGBFillColor(ctx: *mut c_void, r: f64, g: f64, b: f64, a: f64);
        fn CGContextFillRect(ctx: *mut c_void, rect: CGRect);
        fn CGContextSetInterpolationQuality(ctx: *mut c_void, quality: i32);
        fn CGContextTranslateCTM(ctx: *mut c_void, tx: f64, ty: f64);
        fn CGContextRotateCTM(ctx: *mut c_void, angle: f64);
        fn CGContextScaleCTM(ctx: *mut c_void, sx: f64, sy: f64);
        fn CGContextClipToRect(ctx: *mut c_void, rect: CGRect);
        fn CGContextDrawPDFPage(ctx: *mut c_void, page: *mut c_void);
        fn CGContextFlush(ctx: *mut c_void);
        fn CGContextRelease(ctx: *mut c_void);
    }

    struct RawPdfDoc(*mut c_void);

    // SAFETY: All access to `CGPDFDocumentRef` is serialized behind a `Mutex`.
    unsafe impl Send for RawPdfDoc {}

    impl Drop for RawPdfDoc {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CGPDFDocumentRelease(self.0) };
            }
        }
    }

    pub struct PdfDocument {
        doc: Mutex<RawPdfDoc>,
        pages: Vec<PdfPageSize>,
    }

    impl PdfDocument {
        pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
            if bytes.is_empty() {
                return Err(anyhow!("PDF file is empty"));
            }
            let raw = unsafe {
                let data = CFDataCreate(std::ptr::null(), bytes.as_ptr(), bytes.len() as isize);
                if data.is_null() {
                    return Err(anyhow!("Failed to allocate CFData for PDF"));
                }
                let provider = CGDataProviderCreateWithCFData(data);
                CFRelease(data);
                if provider.is_null() {
                    return Err(anyhow!("Failed to create CGDataProvider for PDF"));
                }
                let doc = CGPDFDocumentCreateWithProvider(provider);
                CGDataProviderRelease(provider);
                if doc.is_null() {
                    return Err(anyhow!("Invalid or corrupted PDF document"));
                }
                RawPdfDoc(doc)
            };

            let encrypted_locked =
                unsafe { CGPDFDocumentIsEncrypted(raw.0) && !CGPDFDocumentIsUnlocked(raw.0) };
            if encrypted_locked {
                return Err(anyhow!("PDF document is password-protected"));
            }

            let count = unsafe { CGPDFDocumentGetNumberOfPages(raw.0) };
            if count == 0 {
                return Err(anyhow!("PDF document has no pages"));
            }

            let mut pages = Vec::with_capacity(count);
            for page_number in 1..=count {
                let page = unsafe { CGPDFDocumentGetPage(raw.0, page_number) };
                if page.is_null() {
                    return Err(anyhow!("Failed to read PDF page {page_number}"));
                }
                let rect = unsafe { CGPDFPageGetBoxRect(page, K_CG_PDF_CROP_BOX) };
                let rotation = unsafe { CGPDFPageGetRotationAngle(page) }.rem_euclid(360);
                let w = rect.size.width.abs() as f32;
                let h = rect.size.height.abs() as f32;
                let (width, height) = if rotation % 180 == 0 { (w, h) } else { (h, w) };
                pages.push(PdfPageSize {
                    width: width.max(1.0),
                    height: height.max(1.0),
                });
            }

            Ok(Self {
                doc: Mutex::new(raw),
                pages,
            })
        }

        pub fn pages(&self) -> &[PdfPageSize] {
            &self.pages
        }

        pub fn render_page(
            &self,
            page_index: usize,
            pixel_width: u32,
            pixel_height: u32,
        ) -> Result<Arc<RenderImage>> {
            let width = pixel_width.clamp(1, MAX_RENDER_SIDE);
            let height = pixel_height.clamp(1, MAX_RENDER_SIDE);
            let w = width as usize;
            let h = height as usize;
            let byte_len = w
                .checked_mul(h)
                .and_then(|n| n.checked_mul(4))
                .ok_or_else(|| anyhow!("PDF render dimensions overflow"))?;
            let mut bgra = vec![0u8; byte_len];

            {
                let guard = self
                    .doc
                    .lock()
                    .map_err(|_| anyhow!("PDF document lock poisoned"))?;
                let page = unsafe { CGPDFDocumentGetPage(guard.0, page_index + 1) };
                if page.is_null() {
                    return Err(anyhow!("PDF page {} out of range", page_index + 1));
                }

                let rect = unsafe { CGPDFPageGetBoxRect(page, K_CG_PDF_CROP_BOX) };
                let rotation = unsafe { CGPDFPageGetRotationAngle(page) }.rem_euclid(360);
                let pw = rect.size.width.abs();
                let ph = rect.size.height.abs();
                let (shown_w, shown_h) = if rotation % 180 == 0 {
                    (pw, ph)
                } else {
                    (ph, pw)
                };
                if shown_w <= 0.0 || shown_h <= 0.0 {
                    return Err(anyhow!("Invalid PDF page dimensions"));
                }

                let color_space = unsafe { CGColorSpaceCreateDeviceRGB() };
                if color_space.is_null() {
                    return Err(anyhow!("Failed to create RGB color space"));
                }
                let bitmap_info =
                    K_CG_BITMAP_BYTE_ORDER_32_LITTLE | K_CG_IMAGE_ALPHA_PREMULTIPLIED_FIRST;
                let ctx = unsafe {
                    CGBitmapContextCreate(
                        bgra.as_mut_ptr().cast(),
                        w,
                        h,
                        8,
                        w * 4,
                        color_space,
                        bitmap_info,
                    )
                };
                unsafe { CGColorSpaceRelease(color_space) };
                if ctx.is_null() {
                    return Err(anyhow!("Failed to create CoreGraphics bitmap context"));
                }

                unsafe {
                    let full_rect = CGRect {
                        origin: CGPoint { x: 0.0, y: 0.0 },
                        size: CGSize {
                            width: w as f64,
                            height: h as f64,
                        },
                    };
                    CGContextSetRGBFillColor(ctx, 1.0, 1.0, 1.0, 1.0);
                    CGContextFillRect(ctx, full_rect);
                    CGContextSetInterpolationQuality(ctx, K_CG_INTERPOLATION_HIGH);

                    let scale = (w as f64 / shown_w).min(h as f64 / shown_h);
                    CGContextTranslateCTM(ctx, w as f64 / 2.0, h as f64 / 2.0);
                    CGContextRotateCTM(ctx, -(rotation as f64).to_radians());
                    CGContextScaleCTM(ctx, scale, scale);
                    let cx = rect.origin.x + rect.size.width / 2.0;
                    let cy = rect.origin.y + rect.size.height / 2.0;
                    CGContextTranslateCTM(ctx, -cx, -cy);
                    CGContextClipToRect(ctx, rect);
                    CGContextDrawPDFPage(ctx, page);
                    CGContextFlush(ctx);
                    CGContextRelease(ctx);
                }
            }

            let image_buffer = image::RgbaImage::from_raw(width, height, bgra)
                .ok_or_else(|| anyhow!("Failed to construct PDF RenderImage buffer"))?;
            Ok(Arc::new(RenderImage::new(vec![image::Frame::new(
                image_buffer,
            )])))
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use std::sync::Arc;

    use anyhow::{Result, anyhow};
    use gpui::RenderImage;

    use super::PdfPageSize;

    pub struct PdfDocument;

    impl PdfDocument {
        pub fn from_bytes(_bytes: &[u8]) -> Result<Self> {
            Err(anyhow!("Native PDF preview is currently supported on macOS"))
        }

        pub fn pages(&self) -> &[PdfPageSize] {
            &[]
        }

        pub fn render_page(
            &self,
            _page_index: usize,
            _pixel_width: u32,
            _pixel_height: u32,
        ) -> Result<Arc<RenderImage>> {
            Err(anyhow!("Native PDF preview is currently supported on macOS"))
        }
    }
}

pub use platform::PdfDocument;

pub fn is_pdf_path(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
}

pub struct PdfItem {
    project_path: ProjectPath,
    entry_id: Option<ProjectEntryId>,
    abs_path: Option<PathBuf>,
    file_name: SharedString,
    document: Arc<PdfDocument>,
}

impl project::ProjectItem for PdfItem {
    fn try_open(
        project: &Entity<Project>,
        path: &ProjectPath,
        cx: &mut App,
    ) -> Option<Task<Result<Entity<Self>>>> {
        if !is_pdf_path(path.path.as_std_path()) {
            return None;
        }

        let worktree = project.read(cx).worktree_for_id(path.worktree_id, cx)?;
        let abs_path = worktree.read(cx).absolutize(&path.path);
        let entry_id = worktree
            .read(cx)
            .entry_for_path(&path.path)
            .map(|entry| entry.id);
        let file_name: SharedString = path
            .path
            .file_name()
            .unwrap_or("Document.pdf")
            .to_string()
            .into();
        let project_path = path.clone();

        Some(cx.spawn(async move |cx| {
            let abs_path_for_read = abs_path.clone();
            let document = cx
                .background_spawn(async move {
                    let metadata = std::fs::metadata(&abs_path_for_read).with_context(|| {
                        format!("Failed to stat PDF '{}'", abs_path_for_read.display())
                    })?;
                    if metadata.len() > MAX_PDF_FILE_BYTES {
                        return Err(anyhow!("PDF file exceeds 256 MB preview limit"));
                    }
                    let bytes = std::fs::read(&abs_path_for_read).with_context(|| {
                        format!("Failed to read PDF '{}'", abs_path_for_read.display())
                    })?;
                    PdfDocument::from_bytes(&bytes).map(Arc::new)
                })
                .await?;

            Ok(cx.new(|_| PdfItem {
                project_path,
                entry_id,
                abs_path: Some(abs_path),
                file_name,
                document,
            }))
        }))
    }

    fn entry_id(&self, _cx: &App) -> Option<ProjectEntryId> {
        self.entry_id
    }

    fn project_path(&self, _cx: &App) -> Option<ProjectPath> {
        Some(self.project_path.clone())
    }

    fn is_dirty(&self) -> bool {
        false
    }
}

struct CachedPage {
    image: Arc<RenderImage>,
    zoom_bits: u32,
}

pub struct PdfView {
    pdf_item: Entity<PdfItem>,
    project: Entity<Project>,
    focus_handle: FocusHandle,
    scroll_handle: ScrollHandle,
    zoom_level: f32,
    current_page: usize,
    rendered_pages: HashMap<usize, CachedPage>,
    in_flight_pages: HashSet<usize>,
    render_generation: u64,
    _render_tasks: Vec<Task<()>>,
}

impl PdfView {
    pub fn new(
        pdf_item: Entity<PdfItem>,
        project: Entity<Project>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            pdf_item,
            project,
            focus_handle: cx.focus_handle(),
            scroll_handle: ScrollHandle::new(),
            zoom_level: 1.0,
            current_page: 0,
            rendered_pages: HashMap::new(),
            in_flight_pages: HashSet::new(),
            render_generation: 0,
            _render_tasks: Vec::new(),
        }
    }

    fn page_count(&self, cx: &App) -> usize {
        self.pdf_item.read(cx).document.pages().len()
    }

    fn clear_cache(&mut self, window: &mut Window) {
        self.render_generation = self.render_generation.wrapping_add(1);
        self.in_flight_pages.clear();
        self._render_tasks.clear();
        for (_, cached) in self.rendered_pages.drain() {
            window.drop_image(cached.image).ok();
        }
    }

    fn set_zoom(&mut self, new_zoom: f32, window: &mut Window, cx: &mut Context<Self>) {
        let clamped = new_zoom.clamp(MIN_PDF_ZOOM, MAX_PDF_ZOOM);
        if (clamped - self.zoom_level).abs() < 0.005 {
            return;
        }
        let ratio = clamped / self.zoom_level;
        self.zoom_level = clamped;
        let current_offset = self.scroll_handle.offset();
        self.scroll_handle
            .set_offset(point(current_offset.x, current_offset.y * ratio));
        self.clear_cache(window);
        cx.notify();
    }

    fn zoom_in(&mut self, _: &ZoomIn, window: &mut Window, cx: &mut Context<Self>) {
        self.set_zoom(self.zoom_level * PDF_ZOOM_STEP, window, cx);
    }

    fn zoom_out(&mut self, _: &ZoomOut, window: &mut Window, cx: &mut Context<Self>) {
        self.set_zoom(self.zoom_level / PDF_ZOOM_STEP, window, cx);
    }

    fn reset_zoom(&mut self, _: &ResetZoom, window: &mut Window, cx: &mut Context<Self>) {
        self.set_zoom(1.0, window, cx);
    }

    fn fit_width(&mut self, _: &FitWidth, window: &mut Window, cx: &mut Context<Self>) {
        let viewport_width = f32::from(self.scroll_handle.bounds().size.width);
        let first_width = self
            .pdf_item
            .read(cx)
            .document
            .pages()
            .get(self.current_page)
            .or_else(|| self.pdf_item.read(cx).document.pages().first())
            .map(|p| p.width)
            .unwrap_or(612.0);
        if viewport_width > CANVAS_PADDING_PX * 2.0 && first_width > 0.0 {
            let target_zoom = (viewport_width - CANVAS_PADDING_PX * 2.0) / first_width;
            self.set_zoom(target_zoom, window, cx);
        } else {
            self.set_zoom(1.0, window, cx);
        }
    }

    fn scroll_to_page(&mut self, target_page: usize, cx: &mut Context<Self>) {
        let pages = self.pdf_item.read(cx).document.pages();
        if pages.is_empty() {
            return;
        }
        let clamped = target_page.min(pages.len() - 1);
        let mut y = CANVAS_PADDING_PX;
        for page in &pages[..clamped] {
            y += page.height * self.zoom_level + PAGE_GAP_PX;
        }
        self.current_page = clamped;
        self.scroll_handle
            .set_offset(point(self.scroll_handle.offset().x, px(-(y - CANVAS_PADDING_PX))));
        cx.notify();
    }

    fn next_page(&mut self, _: &NextPage, _window: &mut Window, cx: &mut Context<Self>) {
        let next = (self.current_page + 1).min(self.page_count(cx).saturating_sub(1));
        self.scroll_to_page(next, cx);
    }

    fn prev_page(&mut self, _: &PrevPage, _window: &mut Window, cx: &mut Context<Self>) {
        let prev = self.current_page.saturating_sub(1);
        self.scroll_to_page(prev, cx);
    }

    fn reveal_in_file_manager(
        &mut self,
        _: &RevealInFileManager,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(abs_path) = self.pdf_item.read(cx).abs_path.clone() {
            self.project
                .update(cx, |project, cx| project.reveal_path(&abs_path, cx));
        }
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
            let factor = if delta > 0.0 {
                1.0 + delta.abs() * 0.008
            } else {
                1.0 / (1.0 + delta.abs() * 0.008)
            };
            self.set_zoom(self.zoom_level * factor, window, cx);
            cx.stop_propagation();
        }
    }

    fn visible_page_range(&self, cx: &App) -> (usize, usize) {
        let pages = self.pdf_item.read(cx).document.pages();
        if pages.is_empty() {
            return (0, 0);
        }
        let scroll_top = (-f32::from(self.scroll_handle.offset().y)).max(0.0);
        let viewport_height = f32::from(self.scroll_handle.bounds().size.height).max(800.0);
        let scroll_bottom = scroll_top + viewport_height;

        let mut y = CANVAS_PADDING_PX;
        let mut first = 0usize;
        let mut last = 0usize;
        let mut found_first = false;

        for (index, page) in pages.iter().enumerate() {
            let page_h = page.height * self.zoom_level;
            let page_bottom = y + page_h;
            if page_bottom >= scroll_top && y <= scroll_bottom {
                if !found_first {
                    first = index;
                    found_first = true;
                }
                last = index;
            }
            y = page_bottom + PAGE_GAP_PX;
        }

        if !found_first {
            let clamped = self.current_page.min(pages.len() - 1);
            (clamped, clamped)
        } else {
            (first, last)
        }
    }

    fn ensure_visible_pages_rendered(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pages = self.pdf_item.read(cx).document.pages().to_vec();
        if pages.is_empty() {
            return;
        }
        let (first_vis, last_vis) = self.visible_page_range(cx);
        self.current_page = first_vis;

        let prefetch_start = first_vis.saturating_sub(1);
        let prefetch_end = (last_vis + 2).min(pages.len() - 1);

        // Evict distant pages when cache grows beyond budget.
        if self.rendered_pages.len() > MAX_CACHED_PAGES {
            let evict_keys: Vec<usize> = self
                .rendered_pages
                .keys()
                .copied()
                .filter(|&idx| idx + 4 < prefetch_start || idx > prefetch_end + 4)
                .collect();
            for key in evict_keys {
                if let Some(evicted) = self.rendered_pages.remove(&key) {
                    window.drop_image(evicted.image).ok();
                }
            }
        }

        let scale_factor = window.scale_factor().max(1.0);
        let zoom_bits = self.zoom_level.to_bits();
        let generation = self.render_generation;
        let document = self.pdf_item.read(cx).document.clone();

        for page_index in prefetch_start..=prefetch_end {
            let already_valid = self
                .rendered_pages
                .get(&page_index)
                .is_some_and(|cached| cached.zoom_bits == zoom_bits);
            if already_valid || self.in_flight_pages.contains(&page_index) {
                continue;
            }

            self.in_flight_pages.insert(page_index);
            let page_size = pages[page_index];
            let pixel_width = (page_size.width * self.zoom_level * scale_factor)
                .round()
                .clamp(1.0, MAX_RENDER_SIDE as f32) as u32;
            let pixel_height = (page_size.height * self.zoom_level * scale_factor)
                .round()
                .clamp(1.0, MAX_RENDER_SIDE as f32) as u32;
            let doc_clone = document.clone();

            let task = cx.spawn_in(window, async move |this, cx| {
                let render_result = cx
                    .background_spawn(async move {
                        doc_clone.render_page(page_index, pixel_width, pixel_height)
                    })
                    .await;

                this.update_in(cx, |view, window, cx| {
                    view.in_flight_pages.remove(&page_index);
                    if view.render_generation != generation {
                        if let Ok(stale_image) = render_result {
                            window.drop_image(stale_image).ok();
                        }
                        return;
                    }
                    if let Ok(image) = render_result {
                        if let Some(old) = view.rendered_pages.insert(
                            page_index,
                            CachedPage {
                                image,
                                zoom_bits,
                            },
                        ) {
                            window.drop_image(old.image).ok();
                        }
                        cx.notify();
                    }
                })
                .ok();
            });
            self._render_tasks.push(task);
        }
    }
}

impl EventEmitter<()> for PdfView {}

impl Focusable for PdfView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Item for PdfView {
    type Event = ();

    fn for_each_project_item(
        &self,
        cx: &App,
        f: &mut dyn FnMut(gpui::EntityId, &dyn project::ProjectItem),
    ) {
        f(self.pdf_item.entity_id(), self.pdf_item.read(cx))
    }

    fn buffer_kind(&self, _cx: &App) -> ItemBufferKind {
        ItemBufferKind::Singleton
    }

    fn tab_tooltip_text(&self, cx: &App) -> Option<SharedString> {
        let abs_path = self.pdf_item.read(cx).abs_path.as_ref()?;
        Some(abs_path.compact().to_string_lossy().into_owned().into())
    }

    fn tab_icon(&self, _window: &Window, cx: &App) -> Option<Icon> {
        let path = self.pdf_item.read(cx).project_path.path.as_std_path();
        FileIcons::get_icon(path, cx)
            .map(Icon::from_path)
            .or_else(|| Some(Icon::new(IconName::FileDoc)))
    }

    fn tab_content_text(&self, _detail: usize, cx: &App) -> SharedString {
        self.pdf_item.read(cx).file_name.clone()
    }

    fn can_split(&self) -> bool {
        true
    }

    fn clone_on_split(
        &self,
        _workspace_id: Option<WorkspaceId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<Option<Entity<Self>>>
    where
        Self: Sized,
    {
        let pdf_item = self.pdf_item.clone();
        let project = self.project.clone();
        let zoom_level = self.zoom_level;
        let current_page = self.current_page;
        Task::ready(Some(cx.new(|cx| {
            let mut view = Self::new(pdf_item, project, window, cx);
            view.zoom_level = zoom_level;
            view.current_page = current_page;
            view
        })))
    }

    fn telemetry_event_text(&self) -> Option<&'static str> {
        Some("pdf viewer: open")
    }

    fn to_item_events(_event: &Self::Event, _f: &mut dyn FnMut(ItemEvent)) {}
}

impl ProjectItem for PdfView {
    type Item = PdfItem;

    fn for_project_item(
        project: Entity<Project>,
        _: Option<&Pane>,
        item: Entity<Self::Item>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new(item, project, window, cx)
    }

    fn for_broken_project_item(
        abs_path: &Path,
        is_local: bool,
        e: &anyhow::Error,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<InvalidItemView> {
        Some(InvalidItemView::new(abs_path, is_local, e, window, cx))
    }
}

impl Render for PdfView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_visible_pages_rendered(window, cx);

        let colors = cx.theme().colors();
        let pages = self.pdf_item.read(cx).document.pages().to_vec();
        let page_count = pages.len();
        let current_page_num = (self.current_page + 1).min(page_count.max(1));
        let zoom_pct = format!("{}%", (self.zoom_level * 100.0).round() as i32);
        let file_name = self.pdf_item.read(cx).file_name.clone();
        let page_dim_label = pages
            .get(self.current_page)
            .map(|p| format!("{} × {} pt", p.width.round() as i32, p.height.round() as i32))
            .unwrap_or_default();

        let toolbar = h_flex()
            .debug_selector(|| "pdf-viewer-toolbar".into())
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
                        Label::new(file_name)
                            .size(LabelSize::Small)
                            .weight(gpui::FontWeight::MEDIUM)
                            .color(Color::Default),
                    )
                    .child(
                        Label::new(page_dim_label)
                            .size(LabelSize::XSmall)
                            .color(Color::Muted),
                    ),
            )
            .child(
                h_flex()
                    .gap_1()
                    .items_center()
                    .child(
                        IconButton::new("pdf-prev-page", IconName::ChevronLeft)
                            .icon_size(IconSize::Small)
                            .disabled(self.current_page == 0)
                            .tooltip(Tooltip::text("Previous Page"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.prev_page(&PrevPage, window, cx);
                            })),
                    )
                    .child(
                        Label::new(format!("{current_page_num} / {page_count}"))
                            .size(LabelSize::Small)
                            .color(Color::Default),
                    )
                    .child(
                        IconButton::new("pdf-next-page", IconName::ChevronRight)
                            .icon_size(IconSize::Small)
                            .disabled(self.current_page + 1 >= page_count)
                            .tooltip(Tooltip::text("Next Page"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.next_page(&NextPage, window, cx);
                            })),
                    ),
            )
            .child(
                h_flex()
                    .gap_1()
                    .items_center()
                    .child(
                        IconButton::new("pdf-zoom-out", IconName::Dash)
                            .icon_size(IconSize::Small)
                            .tooltip(Tooltip::text("Zoom Out (⌘-)"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.zoom_out(&ZoomOut, window, cx);
                            })),
                    )
                    .child(
                        div()
                            .id("pdf-zoom-reset")
                            .px_1p5()
                            .py_0p5()
                            .rounded_sm()
                            .cursor_pointer()
                            .hover(|s| s.bg(colors.ghost_element_hover))
                            .tooltip(Tooltip::text("Reset to 100%"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.reset_zoom(&ResetZoom, window, cx);
                            }))
                            .child(
                                Label::new(zoom_pct)
                                    .size(LabelSize::Small)
                                    .color(Color::Default),
                            ),
                    )
                    .child(
                        IconButton::new("pdf-zoom-in", IconName::Plus)
                            .icon_size(IconSize::Small)
                            .tooltip(Tooltip::text("Zoom In (⌘+)"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.zoom_in(&ZoomIn, window, cx);
                            })),
                    )
                    .child(
                        IconButton::new("pdf-fit-width", IconName::Maximize)
                            .icon_size(IconSize::Small)
                            .tooltip(Tooltip::text("Fit Width"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.fit_width(&FitWidth, window, cx);
                            })),
                    ),
            );

        let page_elements = pages.into_iter().enumerate().map(|(page_index, page_size)| {
            let display_w = px(page_size.width * self.zoom_level);
            let display_h = px(page_size.height * self.zoom_level);
            let cached_image = self
                .rendered_pages
                .get(&page_index)
                .map(|cached| cached.image.clone());

            v_flex()
                .items_center()
                .gap_1()
                .child(
                    div()
                        .w(display_w)
                        .h(display_h)
                        .bg(gpui::white())
                        .rounded_xs()
                        .border_1()
                        .border_color(colors.border)
                        .shadow_md()
                        .overflow_hidden()
                        .flex()
                        .items_center()
                        .justify_center()
                        .map(|this| {
                            if let Some(image) = cached_image {
                                this.child(
                                    img(ImageSource::Render(image))
                                        .w(display_w)
                                        .h(display_h),
                                )
                            } else {
                                this.child(
                                    Label::new(format!("Loading page {}…", page_index + 1))
                                        .size(LabelSize::Small)
                                        .color(Color::Muted),
                                )
                            }
                        }),
                )
                .child(
                    Label::new(format!("{}", page_index + 1))
                        .size(LabelSize::XSmall)
                        .color(Color::Muted),
                )
        });

        v_flex()
            .id("pdf-viewer")
            .key_context("PdfViewer")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::zoom_in))
            .on_action(cx.listener(Self::zoom_out))
            .on_action(cx.listener(Self::reset_zoom))
            .on_action(cx.listener(Self::fit_width))
            .on_action(cx.listener(Self::next_page))
            .on_action(cx.listener(Self::prev_page))
            .on_action(cx.listener(Self::reveal_in_file_manager))
            .size_full()
            .bg(colors.surface_background)
            .child(toolbar)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .relative()
                    .on_scroll(cx.listener(Self::handle_scroll_wheel))
                    .child(
                        div()
                            .id("pdf-scroll-container")
                            .size_full()
                            .overflow_scroll()
                            .track_scroll(&self.scroll_handle)
                            .child(
                                v_flex()
                                    .w_full()
                                    .min_h_full()
                                    .py(px(CANVAS_PADDING_PX))
                                    .px(px(CANVAS_PADDING_PX))
                                    .gap(px(PAGE_GAP_PX))
                                    .items_center()
                                    .children(page_elements),
                            ),
                    )
                    .custom_scrollbars(
                        Scrollbars::new(ScrollAxes::Both)
                            .tracked_scroll_handle(&self.scroll_handle)
                            .notify_content(),
                        window,
                        cx,
                    ),
            )
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    fn minimal_two_page_pdf() -> Vec<u8> {
        let mut pdf = Vec::new();
        pdf.extend_from_slice(b"%PDF-1.4\n");
        let mut offsets = Vec::new();

        let objects: &[&[u8]] = &[
            b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n",
            b"2 0 obj\n<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>\nendobj\n",
            b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>\nendobj\n",
            b"4 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] >>\nendobj\n",
        ];

        for obj in objects {
            offsets.push(pdf.len());
            pdf.extend_from_slice(obj);
        }

        let xref_offset = pdf.len();
        pdf.extend_from_slice(format!("xref\n0 {}\n", objects.len() + 1).as_bytes());
        pdf.extend_from_slice(b"0000000000 65535 f \n");
        for offset in offsets {
            pdf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{}\n%%EOF\n",
                objects.len() + 1,
                xref_offset
            )
            .as_bytes(),
        );
        pdf
    }

    #[test]
    fn test_macos_pdf_document_parses_and_renders_pages() {
        let bytes = minimal_two_page_pdf();
        let doc = PdfDocument::from_bytes(&bytes).expect("minimal 2-page PDF should open");
        assert_eq!(doc.pages().len(), 2);
        assert_eq!(doc.pages()[0], PdfPageSize { width: 612.0, height: 792.0 });
        assert_eq!(doc.pages()[1], PdfPageSize { width: 595.0, height: 842.0 });

        let rendered = doc
            .render_page(0, 306, 396)
            .expect("page 0 should rasterize into BGRA RenderImage");
        let size = rendered.size(0);
        assert_eq!(size.width.0, 306);
        assert_eq!(size.height.0, 396);
    }
}
