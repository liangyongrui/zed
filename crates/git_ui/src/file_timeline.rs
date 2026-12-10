use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use buffer_diff::BufferDiff;
use editor::{EditorSettings, MultiBuffer, SplittableEditor};
use file_icons::FileIcons;
use git::repository::{CommitDetails, RepoPath};
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, InteractiveElement,
    IntoElement, ParentElement, Render, ScrollHandle, SharedString, StatefulInteractiveElement,
    Styled, Task, WeakEntity, Window, div, px,
};
use language::{Buffer, Capability};
use project::{Project, ProjectPath, git_store::Repository};
use settings::{DiffViewStyle, Settings as _};
use time::OffsetDateTime;
use ui::{
    Icon, IconButton, IconName, IconSize, Label, LabelSize, ScrollAxes, Scrollbars, Tab, Tooltip,
    WithScrollbar, h_flex, prelude::*, v_flex,
};
use util::ResultExt as _;
use workspace::{
    Toast, Workspace,
    item::{Item, ItemEvent},
    notifications::NotificationId,
};

use crate::local_history::{self, LocalHistoryEntry};

const MAX_GIT_FILE_COMMITS: usize = 150;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TimelineFilter {
    All,
    Git,
    Local,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CompareMode {
    VsCurrent,
    VsPrevious,
}

#[derive(Clone, Debug)]
enum TimelineEntryKind {
    Local(LocalHistoryEntry),
    Git(CommitDetails),
}

#[derive(Clone, Debug)]
struct TimelineEntry {
    id: String,
    timestamp_secs: i64,
    kind: TimelineEntryKind,
}

impl TimelineEntry {
    fn is_git(&self) -> bool {
        matches!(self.kind, TimelineEntryKind::Git(_))
    }

    fn is_local(&self) -> bool {
        matches!(self.kind, TimelineEntryKind::Local(_))
    }

    fn title(&self) -> SharedString {
        match &self.kind {
            TimelineEntryKind::Local(_) => SharedString::from("Local Save"),
            TimelineEntryKind::Git(commit) => {
                let first_line = commit.message.lines().next().unwrap_or("(no message)").trim();
                if first_line.is_empty() {
                    SharedString::from("(no message)")
                } else {
                    SharedString::from(first_line.to_string())
                }
            }
        }
    }

    fn short_label(&self) -> String {
        match &self.kind {
            TimelineEntryKind::Local(entry) => {
                format!("Local Save ({})", format_short_time(entry.timestamp_secs))
            }
            TimelineEntryKind::Git(commit) => {
                let short_sha: String = commit.sha.chars().take(7).collect();
                format!("commit {short_sha}")
            }
        }
    }
}

pub struct FileTimelineView {
    workspace: WeakEntity<Workspace>,
    project: Entity<Project>,
    project_path: ProjectPath,
    abs_path: Option<PathBuf>,
    file_name: SharedString,
    display_path: SharedString,
    live_buffer: Option<Entity<Buffer>>,
    repo_target: Option<(Entity<Repository>, RepoPath)>,
    entries: Vec<TimelineEntry>,
    filter: TimelineFilter,
    compare_mode: CompareMode,
    diff_style: DiffViewStyle,
    selected_id: Option<String>,
    selected_snapshot_text: Option<String>,
    diff_editor: Option<Entity<SplittableEditor>>,
    is_loading_list: bool,
    is_loading_diff: bool,
    status_message: Option<SharedString>,
    focus_handle: FocusHandle,
    scroll_handle: ScrollHandle,
    _load_list_task: Task<()>,
    _load_diff_task: Task<()>,
}

pub fn register(workspace: &mut Workspace, _cx: &mut Context<Workspace>) {
    workspace.register_action(|workspace, _: &git::OpenFileTimeline, window, cx| {
        FileTimelineView::open_for_active_item(workspace, window, cx);
    });
}

impl FileTimelineView {
    pub fn open_for_active_item(
        workspace: &mut Workspace,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) {
        let Some(active_item) = workspace.active_item(cx) else {
            return;
        };
        let Some(project_path) = active_item.project_path(cx) else {
            return;
        };
        Self::open_for_project_path(workspace, &project_path, window, cx);
    }

    pub fn open_for_project_path(
        workspace: &mut Workspace,
        project_path: &ProjectPath,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) {
        // Reuse an existing FileTimelineView tab for this exact file if already open.
        for pane in workspace.panes().to_vec() {
            let existing_idx = pane
                .read(cx)
                .items_of_type::<FileTimelineView>()
                .find(|view| view.read(cx).project_path == *project_path)
                .and_then(|view| pane.read(cx).index_for_item(&view));
            if let Some(idx) = existing_idx {
                pane.update(cx, |pane, cx| {
                    pane.activate_item(idx, true, true, window, cx);
                });
                return;
            }
        }

        let project = workspace.project().clone();
        let workspace_weak = workspace.weak_handle();
        let path_clone = project_path.clone();

        let view = cx.new(|cx| {
            FileTimelineView::new(workspace_weak, project, path_clone, window, cx)
        });
        workspace.active_pane().update(cx, |pane, cx| {
            pane.add_item(Box::new(view), true, true, None, window, cx);
        });
    }

    fn new(
        workspace: WeakEntity<Workspace>,
        project: Entity<Project>,
        project_path: ProjectPath,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let file_name: SharedString = project_path
            .path
            .file_name()
            .unwrap_or("File")
            .to_string()
            .into();
        let display_path: SharedString = project_path.path.as_unix_str().to_string().into();

        let abs_path = project
            .read(cx)
            .worktree_for_id(project_path.worktree_id, cx)
            .map(|worktree| worktree.read(cx).absolutize(&project_path.path));

        let repo_target = project
            .read(cx)
            .git_store()
            .read(cx)
            .repository_and_path_for_project_path(&project_path, cx);

        let diff_style = EditorSettings::get_global(cx).diff_view_style;

        let mut this = Self {
            workspace,
            project,
            project_path,
            abs_path,
            file_name,
            display_path,
            live_buffer: None,
            repo_target,
            entries: Vec::new(),
            filter: TimelineFilter::All,
            compare_mode: CompareMode::VsCurrent,
            diff_style,
            selected_id: None,
            selected_snapshot_text: None,
            diff_editor: None,
            is_loading_list: true,
            is_loading_diff: false,
            status_message: None,
            focus_handle: cx.focus_handle(),
            scroll_handle: ScrollHandle::new(),
            _load_list_task: Task::ready(()),
            _load_diff_task: Task::ready(()),
        };
        this.reload_timeline(window, cx);
        this
    }

    fn reload_timeline(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.is_loading_list = true;
        self.status_message = None;
        cx.notify();

        let project = self.project.clone();
        let project_path = self.project_path.clone();
        let abs_path = self.abs_path.clone();
        let repo_target = self.repo_target.clone();
        let open_buffer_task = project.update(cx, |project, cx| {
            project.open_buffer(project_path.clone(), cx)
        });
        let git_commits_task = repo_target.as_ref().map(|(repo, repo_path)| {
            repo.read(cx)
                .load_file_history(repo_path.clone(), MAX_GIT_FILE_COMMITS, cx)
        });
        let local_root = local_history::default_root();

        self._load_list_task = cx.spawn_in(window, async move |this, cx| {
            let live_buffer = open_buffer_task.await.log_err();

            let local_entries = if let Some(abs_path) = abs_path {
                cx.background_spawn(async move {
                    local_history::list_snapshots(&local_root, &abs_path).unwrap_or_default()
                })
                .await
            } else {
                Vec::new()
            };

            let git_commits = if let Some(task) = git_commits_task {
                task.await.log_err().unwrap_or_default()
            } else {
                Vec::new()
            };

            let mut merged: Vec<TimelineEntry> =
                Vec::with_capacity(local_entries.len() + git_commits.len());
            for local in local_entries {
                merged.push(TimelineEntry {
                    id: format!("local:{}", local.id),
                    timestamp_secs: local.timestamp_secs,
                    kind: TimelineEntryKind::Local(local),
                });
            }
            for commit in git_commits {
                merged.push(TimelineEntry {
                    id: format!("git:{}", commit.sha),
                    timestamp_secs: commit.commit_timestamp,
                    kind: TimelineEntryKind::Git(commit),
                });
            }
            merged.sort_by(|a, b| {
                b.timestamp_secs
                    .cmp(&a.timestamp_secs)
                    .then_with(|| b.is_local().cmp(&a.is_local()))
            });

            this.update_in(cx, |this, window, cx| {
                this.live_buffer = live_buffer;
                this.entries = merged;
                this.is_loading_list = false;

                let keep_selection = this
                    .selected_id
                    .as_ref()
                    .is_some_and(|id| this.filtered_entries().any(|e| &e.id == id));
                if !keep_selection {
                    let first_id = this.filtered_entries().next().map(|e| e.id.clone());
                    this.selected_id = first_id;
                }

                if this.selected_id.is_some() {
                    this.load_diff_for_selection(window, cx);
                } else {
                    this.diff_editor = None;
                    this.selected_snapshot_text = None;
                }
                cx.notify();
            })
            .ok();
        });
    }

    fn filtered_entries(&self) -> impl Iterator<Item = &TimelineEntry> {
        self.entries.iter().filter(|entry| match self.filter {
            TimelineFilter::All => true,
            TimelineFilter::Git => entry.is_git(),
            TimelineFilter::Local => entry.is_local(),
        })
    }

    fn selected_entry_and_previous(&self) -> Option<(TimelineEntry, Option<TimelineEntry>)> {
        let selected_id = self.selected_id.as_deref()?;
        let filtered: Vec<&TimelineEntry> = self.filtered_entries().collect();
        let pos = filtered.iter().position(|e| e.id == selected_id)?;
        let current = filtered[pos].clone();
        let previous = filtered.get(pos + 1).copied().cloned();
        Some((current, previous))
    }

    fn set_filter(&mut self, filter: TimelineFilter, window: &mut Window, cx: &mut Context<Self>) {
        if self.filter == filter {
            return;
        }
        self.filter = filter;
        let still_visible = self
            .selected_id
            .as_ref()
            .is_some_and(|id| self.filtered_entries().any(|e| &e.id == id));
        if !still_visible {
            let first_id = self.filtered_entries().next().map(|e| e.id.clone());
            self.selected_id = first_id;
            if self.selected_id.is_some() {
                self.load_diff_for_selection(window, cx);
            } else {
                self.diff_editor = None;
                self.selected_snapshot_text = None;
            }
        }
        cx.notify();
    }

    fn select_entry(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_id.as_deref() == Some(id.as_str()) {
            return;
        }
        self.selected_id = Some(id);
        self.load_diff_for_selection(window, cx);
        cx.notify();
    }

    fn toggle_compare_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.compare_mode = match self.compare_mode {
            CompareMode::VsCurrent => CompareMode::VsPrevious,
            CompareMode::VsPrevious => CompareMode::VsCurrent,
        };
        if self.selected_id.is_some() {
            self.load_diff_for_selection(window, cx);
        }
        cx.notify();
    }

    fn toggle_diff_style(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.diff_style = match self.diff_style {
            DiffViewStyle::Split => DiffViewStyle::Unified,
            DiffViewStyle::Unified => DiffViewStyle::Split,
        };
        if self.selected_id.is_some() {
            self.load_diff_for_selection(window, cx);
        }
        cx.notify();
    }

    fn load_entry_text_task(
        &self,
        entry: &TimelineEntry,
        cx: &App,
    ) -> Task<anyhow::Result<String>> {
        match &entry.kind {
            TimelineEntryKind::Local(local) => {
                let root = local_history::default_root();
                let abs_path = self.abs_path.clone();
                let id = local.id.clone();
                cx.background_spawn(async move {
                    let Some(abs_path) = abs_path else {
                        return Ok(String::new());
                    };
                    local_history::read_snapshot(&root, &abs_path, &id)
                })
            }
            TimelineEntryKind::Git(commit) => {
                let Some((repo, repo_path)) = self.repo_target.clone() else {
                    return Task::ready(Ok(String::new()));
                };
                let sha = commit.sha.to_string();
                let task = repo.read(cx).load_file_at_revision(repo_path, sha, cx);
                cx.background_spawn(async move { Ok(task.await?.unwrap_or_default()) })
            }
        }
    }

    fn load_diff_for_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((selected, previous)) = self.selected_entry_and_previous() else {
            self.diff_editor = None;
            self.selected_snapshot_text = None;
            return;
        };

        self.is_loading_diff = true;
        self.status_message = None;
        cx.notify();

        let selected_task = self.load_entry_text_task(&selected, cx);
        let compare_mode = self.compare_mode;
        let previous_task = if compare_mode == CompareMode::VsPrevious {
            previous.as_ref().map(|prev| self.load_entry_text_task(prev, cx))
        } else {
            None
        };
        let live_buffer = self.live_buffer.clone();
        let diff_style = self.diff_style;
        let project = self.project.clone();
        let workspace_weak = self.workspace.clone();

        self._load_diff_task = cx.spawn_in(window, async move |this, cx| {
            let selected_text = match selected_task.await {
                Ok(text) => text,
                Err(err) => {
                    this.update(cx, |this, cx| {
                        this.is_loading_diff = false;
                        this.status_message = Some(SharedString::from(format!(
                            "Failed to load snapshot: {err}"
                        )));
                        cx.notify();
                    })
                    .ok();
                    return;
                }
            };

            let previous_text = if let Some(prev_task) = previous_task {
                prev_task.await.unwrap_or_default()
            } else {
                String::new()
            };

            let Some(workspace_entity) = workspace_weak.upgrade() else {
                return;
            };

            let (base_text, target_buffer) = match (compare_mode, live_buffer.clone()) {
                (CompareMode::VsCurrent, Some(live)) => (selected_text.clone(), live),
                _ => {
                    let Ok(target) = cx.update(|_, cx| {
                        build_readonly_snapshot_buffer(
                            selected_text.clone(),
                            live_buffer.as_ref(),
                            cx,
                        )
                    }) else {
                        return;
                    };
                    (previous_text, target)
                }
            };

            let Ok(base_buffer) = cx.update(|_, cx| {
                build_readonly_snapshot_buffer(base_text.clone(), live_buffer.as_ref(), cx)
            }) else {
                return;
            };

            let Ok(diff_buffer) = cx.update(|_, cx| {
                let target_snapshot = target_buffer.read(cx).snapshot();
                cx.new(|cx| {
                    let mut diff = BufferDiff::new_with_base_text_buffer(
                        &target_snapshot.text,
                        base_buffer.clone(),
                        cx,
                    );
                    diff.set_operations(Arc::new(buffer_diff::RestoreDiffOperations));
                    diff
                })
            }) else {
                return;
            };

            let target_snapshot = target_buffer.read_with(cx, |buffer, _| buffer.snapshot());
            let base_snapshot = base_buffer.read_with(cx, |buffer, _| buffer.snapshot());
            let base_arc: Arc<str> = Arc::from(base_text);

            let diff_update = diff_buffer
                .update(cx, |diff, cx| {
                    diff.update_diff(
                        target_snapshot.text.clone(),
                        &base_snapshot,
                        Some(base_arc),
                        cx,
                    )
                })
                .await;
            diff_buffer.update(cx, |diff, cx| diff.set_snapshot(diff_update, cx));

            this.update_in(cx, |this, window, cx| {
                let multibuffer = cx.new(|cx| {
                    let mut multibuffer = MultiBuffer::singleton(target_buffer.clone(), cx);
                    multibuffer.add_diff(diff_buffer.clone(), cx);
                    multibuffer
                });
                let editor = cx.new(|cx| {
                    SplittableEditor::new(
                        diff_style,
                        multibuffer,
                        project.clone(),
                        workspace_entity.clone(),
                        window,
                        cx,
                    )
                });
                this.selected_snapshot_text = Some(selected_text);
                this.diff_editor = Some(editor);
                this.is_loading_diff = false;
                cx.notify();
            })
            .ok();
        });
    }

    fn restore_selected_version(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(snapshot_text) = self.selected_snapshot_text.clone() else {
            return;
        };
        let Some(live_buffer) = self.live_buffer.clone() else {
            return;
        };
        let label = self
            .selected_entry_and_previous()
            .map(|(entry, _)| entry.short_label())
            .unwrap_or_else(|| "selected snapshot".to_string());
        let file_name = self.file_name.clone();

        live_buffer.update(cx, |buffer, cx| {
            let full_len = buffer.len();
            buffer.edit([(0..full_len, snapshot_text)], None, cx);
        });
        self.project
            .update(cx, |project, cx| project.save_buffer(live_buffer, cx))
            .detach_and_log_err(cx);

        self.workspace
            .update(cx, |workspace, cx| {
                workspace.show_toast(
                    Toast::new(
                        NotificationId::Named("file-timeline-restore".into()),
                        format!("Restored {file_name} from {label} (⌘Z to undo)"),
                    ),
                    cx,
                );
            })
            .log_err();

        self.load_diff_for_selection(window, cx);
        cx.notify();
    }
}

fn build_readonly_snapshot_buffer(
    text: String,
    template: Option<&Entity<Buffer>>,
    cx: &mut App,
) -> Entity<Buffer> {
    let (language, language_registry) = template
        .map(|buf| {
            let b = buf.read(cx);
            (b.language().cloned(), b.language_registry())
        })
        .unwrap_or((None, None));
    cx.new(|cx| {
        let mut buffer = Buffer::local(text, cx);
        if let Some(registry) = language_registry {
            buffer.set_language_registry(registry);
        }
        buffer.set_language(language, cx);
        buffer.set_capability(Capability::ReadOnly, cx);
        buffer
    })
}

fn format_relative_time(timestamp_secs: i64) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    let diff = now.saturating_sub(timestamp_secs);
    if diff < 60 {
        "just now".to_string()
    } else if diff < 3600 {
        format!("{}m ago", diff / 60)
    } else if diff < 86_400 {
        format!("{}h ago", diff / 3600)
    } else if diff < 86_400 * 30 {
        format!("{}d ago", diff / 86_400)
    } else {
        format_short_time(timestamp_secs)
    }
}

fn format_short_time(timestamp_secs: i64) -> String {
    let Ok(dt) = OffsetDateTime::from_unix_timestamp(timestamp_secs) else {
        return String::new();
    };
    let local = time::UtcOffset::current_local_offset()
        .map(|offset| dt.to_offset(offset))
        .unwrap_or(dt);
    format!(
        "{:02}-{:02} {:02}:{:02}",
        local.month() as u8,
        local.day(),
        local.hour(),
        local.minute()
    )
}

impl EventEmitter<ItemEvent> for FileTimelineView {}

impl Focusable for FileTimelineView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Item for FileTimelineView {
    type Event = ItemEvent;

    fn tab_icon(&self, _window: &Window, cx: &App) -> Option<Icon> {
        FileIcons::get_icon(self.project_path.path.as_std_path(), cx)
            .map(Icon::from_path)
            .or_else(|| Some(Icon::new(IconName::HistoryRerun)))
    }

    fn tab_content_text(&self, _detail: usize, _cx: &App) -> SharedString {
        format!("Timeline: {}", self.file_name).into()
    }

    fn telemetry_event_text(&self) -> Option<&'static str> {
        Some("file timeline: open")
    }

    fn to_item_events(event: &Self::Event, f: &mut dyn FnMut(ItemEvent)) {
        f(*event);
    }
}

impl Render for FileTimelineView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors().clone();
        let warning_color = cx.theme().status().warning;
        let total_count = self.entries.len();
        let git_count = self.entries.iter().filter(|e| e.is_git()).count();
        let local_count = self.entries.iter().filter(|e| e.is_local()).count();
        let filtered: Vec<TimelineEntry> = self.filtered_entries().cloned().collect();
        let can_restore =
            self.selected_snapshot_text.is_some() && self.live_buffer.is_some() && !self.is_loading_diff;

        let filter_pill = |id: &'static str,
                           label: String,
                           filter_kind: TimelineFilter,
                           active: bool,
                           cx: &mut Context<Self>| {
            div()
                .id(id)
                .px_2()
                .py(px(2.))
                .rounded_sm()
                .cursor_pointer()
                .when(active, |this| {
                    this.bg(colors.element_selected)
                        .border_1()
                        .border_color(colors.border)
                })
                .when(!active, |this| {
                    this.border_1()
                        .border_color(gpui::transparent_black())
                        .hover(|s| s.bg(colors.ghost_element_hover))
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.set_filter(filter_kind, window, cx);
                }))
                .child(
                    Label::new(label)
                        .size(LabelSize::XSmall)
                        .weight(if active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .color(if active { Color::Default } else { Color::Muted }),
                )
        };

        let compare_label = match self.compare_mode {
            CompareMode::VsCurrent => "vs Current",
            CompareMode::VsPrevious => "vs Previous",
        };
        let split_label = match self.diff_style {
            DiffViewStyle::Split => "Split",
            DiffViewStyle::Unified => "Unified",
        };

        let header = h_flex()
            .debug_selector(|| "file-timeline-header".into())
            .w_full()
            .h(Tab::container_height(cx))
            .flex_none()
            .px_3()
            .gap_2()
            .items_center()
            .justify_between()
            .bg(colors.toolbar_background)
            .border_b_1()
            .border_color(colors.border)
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .min_w_0()
                    .child(
                        Icon::new(IconName::HistoryRerun)
                            .size(IconSize::Small)
                            .color(Color::Muted),
                    )
                    .child(
                        Label::new(self.display_path.clone())
                            .size(LabelSize::Small)
                            .weight(FontWeight::MEDIUM)
                            .color(Color::Default)
                            .truncate(),
                    )
                    .child(
                        h_flex()
                            .gap_0p5()
                            .p(px(2.))
                            .rounded_md()
                            .bg(colors.surface_background)
                            .border_1()
                            .border_color(colors.border_variant)
                            .child(filter_pill(
                                "timeline-filter-all",
                                format!("All {total_count}"),
                                TimelineFilter::All,
                                self.filter == TimelineFilter::All,
                                cx,
                            ))
                            .child(filter_pill(
                                "timeline-filter-git",
                                format!("Git {git_count}"),
                                TimelineFilter::Git,
                                self.filter == TimelineFilter::Git,
                                cx,
                            ))
                            .child(filter_pill(
                                "timeline-filter-local",
                                format!("Local {local_count}"),
                                TimelineFilter::Local,
                                self.filter == TimelineFilter::Local,
                                cx,
                            )),
                    ),
            )
            .child(
                h_flex()
                    .gap_1p5()
                    .items_center()
                    .flex_none()
                    .child(
                        div()
                            .id("timeline-toggle-compare")
                            .px_2()
                            .py(px(2.))
                            .rounded_sm()
                            .border_1()
                            .border_color(colors.border_variant)
                            .cursor_pointer()
                            .hover(|s| s.bg(colors.ghost_element_hover))
                            .tooltip(Tooltip::text(
                                "Switch between comparing against current file or previous version",
                            ))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.toggle_compare_mode(window, cx);
                            }))
                            .child(
                                Label::new(compare_label)
                                    .size(LabelSize::XSmall)
                                    .color(Color::Default),
                            ),
                    )
                    .child(
                        div()
                            .id("timeline-toggle-diff-style")
                            .px_2()
                            .py(px(2.))
                            .rounded_sm()
                            .border_1()
                            .border_color(colors.border_variant)
                            .cursor_pointer()
                            .hover(|s| s.bg(colors.ghost_element_hover))
                            .tooltip(Tooltip::text("Toggle Split / Unified Diff"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.toggle_diff_style(window, cx);
                            }))
                            .child(
                                Label::new(split_label)
                                    .size(LabelSize::XSmall)
                                    .color(Color::Default),
                            ),
                    )
                    .child(
                        IconButton::new("timeline-refresh", IconName::RotateCw)
                            .icon_size(IconSize::Small)
                            .tooltip(Tooltip::text("Refresh Timeline"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.reload_timeline(window, cx);
                            })),
                    )
                    .child(
                        div()
                            .id("timeline-restore-btn")
                            .px_2()
                            .py(px(3.))
                            .rounded_sm()
                            .bg(if can_restore {
                                colors.text_accent
                            } else {
                                colors.element_disabled
                            })
                            .when(can_restore, |this| {
                                this.cursor_pointer()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.restore_selected_version(window, cx);
                                    }))
                            })
                            .tooltip(Tooltip::text(
                                "Restore selected snapshot into the current file (⌘Z to undo)",
                            ))
                            .child(
                                Label::new("Restore Version")
                                    .size(LabelSize::XSmall)
                                    .weight(FontWeight::SEMIBOLD)
                                    .color(if can_restore {
                                        Color::Custom(colors.elevated_surface_background)
                                    } else {
                                        Color::Muted
                                    }),
                            ),
                    ),
            );

        let selected_id = self.selected_id.clone();
        let sidebar_rows = filtered.into_iter().enumerate().map(|(index, entry)| {
            let is_selected = selected_id.as_deref() == Some(entry.id.as_str());
            let entry_id = entry.id.clone();
            let title = entry.title();
            let (dot_color, meta_line) = match &entry.kind {
                TimelineEntryKind::Local(local) => (
                    warning_color,
                    format!(
                        "{} lines · {} · {}",
                        local.line_count,
                        format_short_time(local.timestamp_secs),
                        format_relative_time(local.timestamp_secs),
                    ),
                ),
                TimelineEntryKind::Git(commit) => {
                    let short_sha: String = commit.sha.chars().take(7).collect();
                    (
                        colors.text_accent,
                        format!(
                            "{} · {} · {}",
                            commit.author_name,
                            short_sha,
                            format_relative_time(commit.commit_timestamp),
                        ),
                    )
                }
            };

            v_flex()
                .id(("timeline-entry", index))
                .w_full()
                .px_2p5()
                .py_1p5()
                .gap_0p5()
                .cursor_pointer()
                .border_b_1()
                .border_color(colors.border_variant.opacity(0.6))
                .when(is_selected, |this| this.bg(colors.element_selected))
                .when(!is_selected, |this| {
                    this.hover(|s| s.bg(colors.ghost_element_hover))
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.select_entry(entry_id.clone(), window, cx);
                }))
                .child(
                    h_flex()
                        .w_full()
                        .gap_1p5()
                        .items_center()
                        .child(
                            div()
                                .size(px(7.))
                                .flex_none()
                                .rounded_full()
                                .bg(dot_color),
                        )
                        .child(
                            div().flex_1().min_w_0().overflow_hidden().child(
                                Label::new(title)
                                    .size(LabelSize::Small)
                                    .weight(if is_selected {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::MEDIUM
                                    })
                                    .color(Color::Default)
                                    .truncate(),
                            ),
                        ),
                )
                .child(
                    div().pl(px(13.)).overflow_hidden().child(
                        Label::new(meta_line)
                            .size(LabelSize::XSmall)
                            .color(Color::Muted)
                            .truncate(),
                    ),
                )
        });

        let sidebar = div()
            .w(px(270.))
            .flex_none()
            .h_full()
            .border_r_1()
            .border_color(colors.border)
            .bg(colors.panel_background)
            .relative()
            .child(
                div()
                    .id("file-timeline-list")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll_handle)
                    .map(|this| {
                        if self.is_loading_list {
                            this.p_4().child(
                                Label::new("Loading timeline…")
                                    .size(LabelSize::Small)
                                    .color(Color::Muted),
                            )
                        } else if total_count == 0 {
                            this.p_4().child(
                                v_flex()
                                    .gap_1()
                                    .child(
                                        Label::new("No history yet")
                                            .size(LabelSize::Small)
                                            .weight(FontWeight::MEDIUM)
                                            .color(Color::Default),
                                    )
                                    .child(
                                        Label::new(
                                            "Local snapshots are captured automatically each time you save this file.",
                                        )
                                        .size(LabelSize::XSmall)
                                        .color(Color::Muted),
                                    ),
                            )
                        } else {
                            this.child(v_flex().w_full().children(sidebar_rows))
                        }
                    }),
            )
            .custom_scrollbars(
                Scrollbars::new(ScrollAxes::Vertical)
                    .tracked_scroll_handle(&self.scroll_handle)
                    .notify_content(),
                window,
                cx,
            );

        let diff_pane = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(colors.editor_background)
            .map(|this| {
                if let Some(message) = &self.status_message {
                    this.flex()
                        .items_center()
                        .justify_center()
                        .p_4()
                        .child(Label::new(message.clone()).color(Color::Error))
                } else if self.is_loading_diff && self.diff_editor.is_none() {
                    this.flex()
                        .items_center()
                        .justify_center()
                        .child(Label::new("Loading diff…").color(Color::Muted))
                } else if let Some(diff_editor) = &self.diff_editor {
                    this.child(diff_editor.clone())
                } else {
                    this.flex().items_center().justify_center().child(
                        Label::new("Select a version on the left to inspect its diff")
                            .color(Color::Muted),
                    )
                }
            });

        v_flex()
            .id("file-timeline-view")
            .key_context("FileTimelineView")
            .track_focus(&self.focus_handle)
            .size_full()
            .child(header)
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(sidebar)
                    .child(diff_pane),
            )
    }
}
