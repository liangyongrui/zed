use std::collections::BTreeMap;
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use collections::HashSet;
use editor::{Editor, EditorEvent, scroll::Autoscroll};
use file_icons::FileIcons;
use gpui::{
    Action, App, AsyncWindowContext, ClickEvent, Context, Entity, EventEmitter, FocusHandle,
    Focusable, FontWeight, InteractiveElement, IntoElement, KeyContext, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Task,
    UniformListScrollHandle, WeakEntity, Window, actions, div, px, uniform_list,
};
use language::{Anchor, Buffer, ToOffset as _, ToPoint as _};
use menu::Confirm;
use project::{
    Project, ProjectPath,
    search::{SearchQuery, SearchResult},
};
use ui::{
    Icon, IconButton, IconName, IconSize, Label, LabelSize, ScrollAxes, Scrollbars, Tooltip,
    WithScrollbar, h_flex, prelude::*, v_flex,
};
use util::{ResultExt as _, paths::PathMatcher};
use workspace::{
    Workspace,
    dock::{DockPosition, Panel, PanelEvent},
};

use crate::{
    EXCLUDE_PLACEHOLDER, INCLUDE_PLACEHOLDER, ProjectSearchView, REPLACE_PLACEHOLDER,
    SearchOptions, project_search::split_glob_patterns,
};

pub const SEARCH_PANEL_KEY: &str = "SearchPanel";
const SEARCH_DEBOUNCE: Duration = Duration::from_millis(180);
const MAX_LINE_PREFIX_CHARS: usize = 36;
const MAX_LINE_SUFFIX_CHARS: usize = 80;
const MAX_MATCH_DISPLAY_CHARS: usize = 80;

actions!(
    search_panel,
    [
        /// Toggles focus on the sidebar search panel.
        ToggleFocus,
        /// Focuses the search input inside the sidebar search panel.
        FocusSearch,
        /// Toggles the inline replace input row in the sidebar search panel.
        ToggleReplace,
        /// Toggles the include/exclude path filter inputs in the sidebar search panel.
        ToggleFilters,
        /// Switches search results between flat file list and directory tree views.
        ToggleTreeView,
        /// Collapses or expands all file and directory groups in the sidebar search panel.
        CollapseAll,
        /// Clears the sidebar search query and results.
        ClearResults,
        /// Opens the current sidebar search query in a full project search tab.
        OpenInEditor,
        /// Closes the sidebar search panel and returns to the project panel.
        ClosePanel,
    ]
);

pub fn init(cx: &mut App) {
    cx.observe_new(|workspace: &mut Workspace, _window, _cx| {
        workspace.register_action(|workspace, _: &ToggleFocus, window, cx| {
            workspace.toggle_panel_focus::<SearchPanel>(window, cx);
        });
        workspace.register_action(|workspace, _: &FocusSearch, window, cx| {
            if let Some(panel) = workspace.focus_panel::<SearchPanel>(window, cx) {
                panel.update(cx, |panel, cx| {
                    panel.focus_query_editor(window, cx);
                });
            }
        });
    })
    .detach();
}

#[derive(Clone)]
struct SearchMatchEntry {
    range: Range<Anchor>,
    row: u32,
    start_col: u32,
    prefix: SharedString,
    matched: SharedString,
    suffix: SharedString,
    dismissed: bool,
}

#[derive(Clone)]
struct SearchFileResults {
    buffer: Entity<Buffer>,
    project_path: ProjectPath,
    relative_path: SharedString,
    file_name: SharedString,
    parent_dir: SharedString,
    matches: Vec<SearchMatchEntry>,
    dismissed: bool,
}

#[derive(Clone, Debug)]
enum VisibleRow {
    Directory {
        path: SharedString,
        display_name: SharedString,
        depth: usize,
        collapsed: bool,
        match_count: usize,
    },
    File {
        file_index: usize,
        depth: usize,
        collapsed: bool,
        active_match_count: usize,
    },
    Match {
        file_index: usize,
        match_index: usize,
        depth: usize,
    },
}

pub struct SearchPanel {
    workspace: WeakEntity<Workspace>,
    project: Entity<Project>,
    focus_handle: FocusHandle,
    query_editor: Entity<Editor>,
    replace_editor: Entity<Editor>,
    include_editor: Entity<Editor>,
    exclude_editor: Entity<Editor>,
    options: SearchOptions,
    show_replace: bool,
    show_filters: bool,
    tree_view: bool,
    dock_position: DockPosition,
    active_query: Option<SearchQuery>,
    files: Vec<SearchFileResults>,
    collapsed_files: HashSet<ProjectPath>,
    collapsed_dirs: HashSet<SharedString>,
    visible_rows: Vec<VisibleRow>,
    selected_row: Option<usize>,
    is_searching: bool,
    limit_reached: bool,
    error_message: Option<SharedString>,
    scroll_handle: UniformListScrollHandle,
    search_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl SearchPanel {
    pub fn load(
        workspace: WeakEntity<Workspace>,
        cx: AsyncWindowContext,
    ) -> Task<Result<Entity<Self>>> {
        cx.spawn(async move |cx| {
            workspace.update_in(cx, |workspace, window, cx| {
                let project = workspace.project().clone();
                let workspace_weak = cx.entity().downgrade();
                cx.new(|cx| SearchPanel::new(workspace_weak, project, window, cx))
            })
        })
    }

    pub fn new(
        workspace: WeakEntity<Workspace>,
        project: Entity<Project>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();

        let query_editor = cx.new(|cx| {
            let mut editor = Editor::single_line(window, cx);
            editor.set_placeholder_text("Search", window, cx);
            editor
        });
        let replace_editor = cx.new(|cx| {
            let mut editor = Editor::single_line(window, cx);
            editor.set_placeholder_text(REPLACE_PLACEHOLDER, window, cx);
            editor
        });
        let include_editor = cx.new(|cx| {
            let mut editor = Editor::single_line(window, cx);
            editor.set_placeholder_text(INCLUDE_PLACEHOLDER, window, cx);
            editor
        });
        let exclude_editor = cx.new(|cx| {
            let mut editor = Editor::single_line(window, cx);
            editor.set_placeholder_text(EXCLUDE_PLACEHOLDER, window, cx);
            editor
        });

        let mut subscriptions = Vec::new();
        for editor in [&query_editor, &include_editor, &exclude_editor] {
            subscriptions.push(cx.subscribe_in(
                editor,
                window,
                |this, _, event: &EditorEvent, window, cx| {
                    if matches!(event, EditorEvent::BufferEdited) {
                        this.schedule_search(true, window, cx);
                    }
                },
            ));
        }
        subscriptions.push(cx.subscribe(
            &replace_editor,
            |_this, _, event: &EditorEvent, cx| {
                if matches!(event, EditorEvent::BufferEdited) {
                    cx.notify();
                }
            },
        ));

        Self {
            workspace,
            project,
            focus_handle,
            query_editor,
            replace_editor,
            include_editor,
            exclude_editor,
            options: SearchOptions::NONE,
            show_replace: false,
            show_filters: false,
            tree_view: false,
            dock_position: DockPosition::Left,
            active_query: None,
            files: Vec::new(),
            collapsed_files: HashSet::default(),
            collapsed_dirs: HashSet::default(),
            visible_rows: Vec::new(),
            selected_row: None,
            is_searching: false,
            limit_reached: false,
            error_message: None,
            scroll_handle: UniformListScrollHandle::new(),
            search_task: None,
            _subscriptions: subscriptions,
        }
    }

    pub fn focus_query_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.query_editor.update(cx, |editor, cx| {
            editor.select_all(&editor::actions::SelectAll, window, cx);
        });
        self.query_editor.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    pub fn deploy_from_action(
        &mut self,
        action: &workspace::DeploySearch,
        initial_query: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(regex) = action.regex {
            self.options.set(SearchOptions::REGEX, regex);
        }
        if let Some(case_sensitive) = action.case_sensitive {
            self.options
                .set(SearchOptions::CASE_SENSITIVE, case_sensitive);
        }
        if let Some(whole_word) = action.whole_word {
            self.options.set(SearchOptions::WHOLE_WORD, whole_word);
        }
        if action.replace_enabled {
            self.show_replace = true;
        }
        if let Some(included_files) = &action.included_files {
            self.show_filters = true;
            self.include_editor
                .update(cx, |editor, cx| editor.set_text(included_files.clone(), window, cx));
        }
        if let Some(excluded_files) = &action.excluded_files {
            self.show_filters = true;
            self.exclude_editor
                .update(cx, |editor, cx| editor.set_text(excluded_files.clone(), window, cx));
        }

        let query_to_set = action.query.clone().or(initial_query);
        if let Some(query) = query_to_set {
            self.query_editor
                .update(cx, |editor, cx| editor.set_text(query, window, cx));
            self.schedule_search(false, window, cx);
        } else if !self.query_editor.read(cx).text(cx).is_empty() {
            self.schedule_search(false, window, cx);
        }

        if action.replace_enabled && !self.query_editor.read(cx).text(cx).is_empty() {
            self.replace_editor.update(cx, |editor, cx| {
                editor.select_all(&editor::actions::SelectAll, window, cx);
            });
            self.replace_editor.focus_handle(cx).focus(window, cx);
        } else {
            self.focus_query_editor(window, cx);
        }
        cx.notify();
    }

    pub fn deploy_in_directory(
        &mut self,
        directory: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_filters = true;
        self.include_editor
            .update(cx, |editor, cx| editor.set_text(directory, window, cx));
        if !self.query_editor.read(cx).text(cx).is_empty() {
            self.schedule_search(false, window, cx);
        }
        self.focus_query_editor(window, cx);
        cx.notify();
    }

    fn toggle_option(
        &mut self,
        option: SearchOptions,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.options.toggle(option);
        self.schedule_search(false, window, cx);
        cx.notify();
    }

    fn toggle_replace(
        &mut self,
        _: &ToggleReplace,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_replace = !self.show_replace;
        if self.show_replace {
            self.replace_editor.focus_handle(cx).focus(window, cx);
        }
        cx.notify();
    }

    fn toggle_filters(
        &mut self,
        _: &ToggleFilters,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_filters = !self.show_filters;
        if self.show_filters {
            self.include_editor.focus_handle(cx).focus(window, cx);
        }
        cx.notify();
    }

    fn toggle_tree_view(
        &mut self,
        _: &ToggleTreeView,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.tree_view = !self.tree_view;
        self.rebuild_visible_rows();
        cx.notify();
    }

    fn collapse_all(&mut self, _: &CollapseAll, _window: &mut Window, cx: &mut Context<Self>) {
        let active_paths: Vec<ProjectPath> = self
            .files
            .iter()
            .filter(|file| !file.dismissed && file.matches.iter().any(|m| !m.dismissed))
            .map(|file| file.project_path.clone())
            .collect();

        let all_files_collapsed = !active_paths.is_empty()
            && active_paths
                .iter()
                .all(|path| self.collapsed_files.contains(path));

        if all_files_collapsed {
            self.collapsed_files.clear();
            self.collapsed_dirs.clear();
        } else {
            for path in active_paths {
                self.collapsed_files.insert(path);
            }
            if self.tree_view {
                for row in &self.visible_rows {
                    if let VisibleRow::Directory { path, .. } = row {
                        self.collapsed_dirs.insert(path.clone());
                    }
                }
            }
        }
        self.rebuild_visible_rows();
        cx.notify();
    }

    fn clear_results(&mut self, _: &ClearResults, window: &mut Window, cx: &mut Context<Self>) {
        self.search_task.take();
        self.query_editor
            .update(cx, |editor, cx| editor.set_text("", window, cx));
        self.active_query = None;
        self.files.clear();
        self.visible_rows.clear();
        self.collapsed_files.clear();
        self.collapsed_dirs.clear();
        self.selected_row = None;
        self.is_searching = false;
        self.limit_reached = false;
        self.error_message = None;
        self.query_editor.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    fn open_in_editor(&mut self, _: &OpenInEditor, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.query_editor.read(cx).text(cx);
        let replacement = self.replace_editor.read(cx).text(cx);
        let include = self.include_editor.read(cx).text(cx);
        let exclude = self.exclude_editor.read(cx).text(cx);
        let options = self.options;
        let show_replace = self.show_replace;
        let show_filters = self.show_filters;

        self.workspace
            .update(cx, |workspace, cx| {
                ProjectSearchView::open_with_state(
                    workspace,
                    query,
                    replacement,
                    include,
                    exclude,
                    options,
                    show_replace,
                    show_filters,
                    window,
                    cx,
                );
            })
            .log_err();
    }

    fn close_panel(&mut self, _: &ClosePanel, window: &mut Window, cx: &mut Context<Self>) {
        let dock_position = self.dock_position;
        self.workspace
            .update(cx, |workspace, cx| {
                let dock = workspace.dock_at_position(dock_position).clone();
                let switched_to_project_panel = dock.update(cx, |dock, cx| {
                    if let Some(project_panel_ix) =
                        dock.panel_index_for_persistent_name("Project Panel", cx)
                    {
                        dock.set_open(true, window, cx);
                        dock.activate_panel(project_panel_ix, window, cx);
                        true
                    } else {
                        dock.set_open(false, window, cx);
                        false
                    }
                });
                if switched_to_project_panel || !dock.read(cx).is_open() {
                    let active_pane = workspace.active_pane().clone();
                    active_pane.update(cx, |pane, cx| {
                        window.focus(&pane.focus_handle(cx), cx);
                    });
                }
            })
            .log_err();
    }

    fn parse_path_matcher(&self, text: &str, cx: &App) -> Result<PathMatcher> {
        let path_style = self.project.read(cx).path_style(cx);
        let patterns: Vec<String> = split_glob_patterns(text)
            .into_iter()
            .map(str::trim)
            .filter(|pattern| !pattern.is_empty())
            .map(str::to_owned)
            .collect();
        Ok(PathMatcher::new(&patterns, path_style)?)
    }

    fn build_search_query(&self, cx: &App) -> Result<Option<SearchQuery>> {
        let query_text = self.query_editor.read(cx).text(cx);
        if query_text.is_empty() {
            return Ok(None);
        }

        let include_text = self.include_editor.read(cx).text(cx);
        let exclude_text = self.exclude_editor.read(cx).text(cx);
        let files_to_include = self.parse_path_matcher(&include_text, cx)?;
        let files_to_exclude = self.parse_path_matcher(&exclude_text, cx)?;

        let whole_word = self.options.contains(SearchOptions::WHOLE_WORD);
        let case_sensitive = self.options.contains(SearchOptions::CASE_SENSITIVE);
        let include_ignored = self.options.contains(SearchOptions::INCLUDE_IGNORED);
        let is_regex = self.options.contains(SearchOptions::REGEX);

        let query = if is_regex {
            SearchQuery::regex(
                query_text,
                whole_word,
                case_sensitive,
                include_ignored,
                false,
                files_to_include,
                files_to_exclude,
                false,
                None,
            )?
        } else {
            SearchQuery::text(
                query_text,
                whole_word,
                case_sensitive,
                include_ignored,
                files_to_include,
                files_to_exclude,
                false,
                None,
            )?
        };
        Ok(Some(query))
    }

    pub fn schedule_search(
        &mut self,
        debounce: bool,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.search_task.take();

        match self.build_search_query(cx) {
            Ok(None) => {
                self.active_query = None;
                self.files.clear();
                self.visible_rows.clear();
                self.selected_row = None;
                self.is_searching = false;
                self.limit_reached = false;
                self.error_message = None;
                cx.notify();
                return;
            }
            Err(error) => {
                self.error_message = Some(SharedString::from(error.to_string()));
                self.is_searching = false;
                cx.notify();
                return;
            }
            Ok(Some(query)) => {
                self.error_message = None;
                self.active_query = Some(query.clone());
                self.is_searching = true;
                self.limit_reached = false;
                self.files.clear();
                self.visible_rows.clear();
                self.selected_row = None;
                cx.notify();

                let project = self.project.clone();
                let task = cx.spawn(async move |this, cx| {
                    if debounce {
                        cx.background_executor().timer(SEARCH_DEBOUNCE).await;
                    }

                    let search_results =
                        project.update(cx, |project, cx| project.search(query, cx));
                    let _driver_task = search_results.task_handle;
                    let rx = search_results.rx;

                    while let Ok(result) = rx.recv().await {
                        match result {
                            SearchResult::Buffer { buffer, ranges } => {
                                if ranges.is_empty() {
                                    continue;
                                }
                                let file_entry = extract_file_results(
                                    buffer.clone(),
                                    &project,
                                    &ranges,
                                    cx,
                                );
                                if let Some(entry) = file_entry {
                                    let _ = this.update(cx, |this, cx| {
                                        this.files.push(entry);
                                        this.files.sort_by(|a, b| {
                                            a.relative_path.as_ref().cmp(b.relative_path.as_ref())
                                        });
                                        this.rebuild_visible_rows();
                                        cx.notify();
                                    });
                                }
                            }
                            SearchResult::LimitReached => {
                                let _ = this.update(cx, |this, cx| {
                                    this.limit_reached = true;
                                    cx.notify();
                                });
                            }
                            SearchResult::WaitingForScan | SearchResult::Searching => {}
                        }
                    }

                    let _ = this.update(cx, |this, cx| {
                        this.is_searching = false;
                        this.rebuild_visible_rows();
                        cx.notify();
                    });
                });
                self.search_task = Some(task);
            }
        }
    }

    fn totals(&self) -> (usize, usize) {
        let mut total_files = 0usize;
        let mut total_matches = 0usize;
        for file in &self.files {
            if file.dismissed {
                continue;
            }
            let count = file.matches.iter().filter(|m| !m.dismissed).count();
            if count > 0 {
                total_files += 1;
                total_matches += count;
            }
        }
        (total_matches, total_files)
    }

    fn rebuild_visible_rows(&mut self) {
        self.visible_rows.clear();

        if !self.tree_view {
            for (file_index, file) in self.files.iter().enumerate() {
                if file.dismissed {
                    continue;
                }
                let active_match_count = file.matches.iter().filter(|m| !m.dismissed).count();
                if active_match_count == 0 {
                    continue;
                }
                let collapsed = self.collapsed_files.contains(&file.project_path);
                self.visible_rows.push(VisibleRow::File {
                    file_index,
                    depth: 0,
                    collapsed,
                    active_match_count,
                });
                if !collapsed {
                    for (match_index, item) in file.matches.iter().enumerate() {
                        if item.dismissed {
                            continue;
                        }
                        self.visible_rows.push(VisibleRow::Match {
                            file_index,
                            match_index,
                            depth: 1,
                        });
                    }
                }
            }
            return;
        }

        // Build directory trie for tree view with VS Code-style single-child folder compaction.
        #[derive(Default)]
        struct DirNode {
            subdirs: BTreeMap<String, DirNode>,
            files: Vec<usize>,
            match_count: usize,
        }

        let mut root = DirNode::default();
        for (file_index, file) in self.files.iter().enumerate() {
            if file.dismissed {
                continue;
            }
            let active_count = file.matches.iter().filter(|m| !m.dismissed).count();
            if active_count == 0 {
                continue;
            }
            let mut node = &mut root;
            node.match_count += active_count;
            if !file.parent_dir.is_empty() {
                for segment in file.parent_dir.split('/').filter(|part| !part.is_empty()) {
                    node = node.subdirs.entry(segment.to_string()).or_default();
                    node.match_count += active_count;
                }
            }
            node.files.push(file_index);
        }

        fn emit_dir(
            node: &DirNode,
            path_prefix: &str,
            depth: usize,
            files: &[SearchFileResults],
            collapsed_dirs: &HashSet<SharedString>,
            collapsed_files: &HashSet<ProjectPath>,
            out: &mut Vec<VisibleRow>,
        ) {
            for (name, child) in &node.subdirs {
                // Compact chains of single-child folders that have no direct files.
                let mut display_parts = vec![name.as_str()];
                let mut full_path = if path_prefix.is_empty() {
                    name.clone()
                } else {
                    format!("{path_prefix}/{name}")
                };
                let mut current = child;
                while current.files.is_empty() && current.subdirs.len() == 1 {
                    if let Some((next_name, next_child)) = current.subdirs.iter().next() {
                        display_parts.push(next_name.as_str());
                        full_path.push('/');
                        full_path.push_str(next_name);
                        current = next_child;
                    } else {
                        break;
                    }
                }

                let dir_path = SharedString::from(full_path.clone());
                let collapsed = collapsed_dirs.contains(&dir_path);
                out.push(VisibleRow::Directory {
                    path: dir_path,
                    display_name: SharedString::from(display_parts.join("/")),
                    depth,
                    collapsed,
                    match_count: current.match_count,
                });
                if !collapsed {
                    emit_dir(
                        current,
                        &full_path,
                        depth + 1,
                        files,
                        collapsed_dirs,
                        collapsed_files,
                        out,
                    );
                }
            }

            for &file_index in &node.files {
                let file = &files[file_index];
                let active_match_count = file.matches.iter().filter(|m| !m.dismissed).count();
                if active_match_count == 0 {
                    continue;
                }
                let collapsed = collapsed_files.contains(&file.project_path);
                out.push(VisibleRow::File {
                    file_index,
                    depth,
                    collapsed,
                    active_match_count,
                });
                if !collapsed {
                    for (match_index, item) in file.matches.iter().enumerate() {
                        if item.dismissed {
                            continue;
                        }
                        out.push(VisibleRow::Match {
                            file_index,
                            match_index,
                            depth: depth + 1,
                        });
                    }
                }
            }
        }

        emit_dir(
            &root,
            "",
            0,
            &self.files,
            &self.collapsed_dirs,
            &self.collapsed_files,
            &mut self.visible_rows,
        );
    }

    fn toggle_directory(&mut self, dir_path: SharedString, cx: &mut Context<Self>) {
        if !self.collapsed_dirs.remove(&dir_path) {
            self.collapsed_dirs.insert(dir_path);
        }
        self.rebuild_visible_rows();
        cx.notify();
    }

    fn toggle_file(&mut self, file_index: usize, cx: &mut Context<Self>) {
        let Some(file) = self.files.get(file_index) else {
            return;
        };
        let path = file.project_path.clone();
        if !self.collapsed_files.remove(&path) {
            self.collapsed_files.insert(path);
        }
        self.rebuild_visible_rows();
        cx.notify();
    }

    fn dismiss_file(&mut self, file_index: usize, cx: &mut Context<Self>) {
        if let Some(file) = self.files.get_mut(file_index) {
            file.dismissed = true;
            self.rebuild_visible_rows();
            cx.notify();
        }
    }

    fn dismiss_match(&mut self, file_index: usize, match_index: usize, cx: &mut Context<Self>) {
        if let Some(file) = self.files.get_mut(file_index)
            && let Some(item) = file.matches.get_mut(match_index)
        {
            item.dismissed = true;
            self.rebuild_visible_rows();
            cx.notify();
        }
    }

    fn open_match(
        &mut self,
        file_index: usize,
        match_index: usize,
        allow_preview: bool,
        focus_editor: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(file) = self.files.get(file_index) else {
            return;
        };
        let Some(item) = file.matches.get(match_index) else {
            return;
        };
        let project_path = file.project_path.clone();
        let buffer = file.buffer.clone();
        let range = item.range.clone();
        let workspace = self.workspace.clone();

        let Some(open_task) = workspace
            .update(cx, |workspace, cx| {
                workspace.open_path_preview(
                    project_path,
                    None,
                    focus_editor,
                    allow_preview,
                    true,
                    window,
                    cx,
                )
            })
            .log_err()
        else {
            return;
        };

        cx.spawn_in(window, async move |_, cx| {
            let Some(item) = open_task.await.log_err() else {
                return;
            };
            let _ = cx.update(|window, cx| {
                if let Some(editor) = item.act_as::<Editor>(cx) {
                    let snapshot = buffer.read(cx).snapshot();
                    let start_point = range.start.to_point(&snapshot);
                    let end_point = range.end.to_point(&snapshot);
                    editor.update(cx, |editor, cx| {
                        let start = text::Point::new(start_point.row, start_point.column);
                        let end = text::Point::new(end_point.row, end_point.column);
                        editor.change_selections(
                            editor::SelectionEffects::scroll(Autoscroll::center()),
                            window,
                            cx,
                            |selections| {
                                selections.select_ranges([start..end]);
                            },
                        );
                    });
                }
            });
        })
        .detach();
    }

    fn replacement_query(&self, cx: &App) -> Option<SearchQuery> {
        let replacement = self.replace_editor.read(cx).text(cx);
        let query = self.active_query.as_ref()?.clone();
        Some(query.with_replacement(replacement))
    }

    fn replace_match(&mut self, file_index: usize, match_index: usize, cx: &mut Context<Self>) {
        let Some(query) = self.replacement_query(cx) else {
            return;
        };
        let Some(file) = self.files.get_mut(file_index) else {
            return;
        };
        let Some(item) = file.matches.get_mut(match_index) else {
            return;
        };
        if item.dismissed {
            return;
        }
        let range = item.range.clone();
        let buffer = file.buffer.clone();
        let applied = apply_replacements_in_buffer(&buffer, &[range], &query, cx);
        if applied > 0 {
            item.dismissed = true;
            self.project
                .update(cx, |project, cx| project.save_buffer(buffer, cx))
                .detach_and_log_err(cx);
            self.rebuild_visible_rows();
            cx.notify();
        }
    }

    fn replace_file(&mut self, file_index: usize, cx: &mut Context<Self>) {
        let Some(query) = self.replacement_query(cx) else {
            return;
        };
        let Some(file) = self.files.get_mut(file_index) else {
            return;
        };
        if file.dismissed {
            return;
        }
        let ranges: Vec<Range<Anchor>> = file
            .matches
            .iter()
            .filter(|m| !m.dismissed)
            .map(|m| m.range.clone())
            .collect();
        if ranges.is_empty() {
            return;
        }
        let buffer = file.buffer.clone();
        let applied = apply_replacements_in_buffer(&buffer, &ranges, &query, cx);
        if applied > 0 {
            for item in &mut file.matches {
                item.dismissed = true;
            }
            file.dismissed = true;
            self.project
                .update(cx, |project, cx| project.save_buffer(buffer, cx))
                .detach_and_log_err(cx);
            self.rebuild_visible_rows();
            cx.notify();
        }
    }

    pub fn replace_all(&mut self, cx: &mut Context<Self>) {
        let Some(query) = self.replacement_query(cx) else {
            return;
        };
        let mut modified_buffers = HashSet::default();
        for file in &mut self.files {
            if file.dismissed {
                continue;
            }
            let ranges: Vec<Range<Anchor>> = file
                .matches
                .iter()
                .filter(|m| !m.dismissed)
                .map(|m| m.range.clone())
                .collect();
            if ranges.is_empty() {
                continue;
            }
            let applied = apply_replacements_in_buffer(&file.buffer, &ranges, &query, cx);
            if applied > 0 {
                modified_buffers.insert(file.buffer.clone());
                for item in &mut file.matches {
                    item.dismissed = true;
                }
                file.dismissed = true;
            }
        }
        if !modified_buffers.is_empty() {
            self.project
                .update(cx, |project, cx| project.save_buffers(modified_buffers, cx))
                .detach_and_log_err(cx);
            self.rebuild_visible_rows();
            cx.notify();
        }
    }

    fn render_option_toggle(
        &self,
        id: &'static str,
        icon: IconName,
        option: SearchOptions,
        tooltip: &'static str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let is_selected = self.options.contains(option);
        IconButton::new(id, icon)
            .icon_size(IconSize::XSmall)
            .toggle_state(is_selected)
            .selected_icon_color(Color::Accent)
            .icon_color(if is_selected {
                Color::Accent
            } else {
                Color::Muted
            })
            .tooltip(Tooltip::text(tooltip))
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.toggle_option(option, window, cx);
            }))
    }

    fn render_row(&self, row_index: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(row) = self.visible_rows.get(row_index).cloned() else {
            return div().into_any_element();
        };
        let colors = cx.theme().colors();
        let hover_bg = colors.ghost_element_hover;
        let selected_bg = colors.element_selected;
        let is_selected = self.selected_row == Some(row_index);
        let match_highlight_bg = cx.theme().status().warning.opacity(0.28);

        match row {
            VisibleRow::Directory {
                path,
                display_name,
                depth,
                collapsed,
                match_count,
            } => {
                let indent = px(8. + depth as f32 * 12.);
                let toggle_path = path.clone();
                h_flex()
                    .id(("search-dir-row", row_index))
                    .w_full()
                    .h(px(24.))
                    .pl(indent)
                    .pr_2()
                    .gap_1()
                    .items_center()
                    .cursor_pointer()
                    .when(is_selected, |this| this.bg(selected_bg))
                    .hover(move |style| style.bg(hover_bg))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected_row = Some(row_index);
                        this.toggle_directory(toggle_path.clone(), cx);
                    }))
                    .child(
                        Icon::new(if collapsed {
                            IconName::ChevronRight
                        } else {
                            IconName::ChevronDown
                        })
                        .size(IconSize::XSmall)
                        .color(Color::Muted),
                    )
                    .child(
                        Icon::new(if collapsed {
                            IconName::Folder
                        } else {
                            IconName::FolderOpen
                        })
                        .size(IconSize::XSmall)
                        .color(Color::Muted),
                    )
                    .child(
                        div().flex_1().min_w_0().overflow_hidden().child(
                            Label::new(display_name)
                                .size(LabelSize::Small)
                                .color(Color::Default)
                                .truncate(),
                        ),
                    )
                    .child(
                        Label::new(match_count.to_string())
                            .size(LabelSize::XSmall)
                            .color(Color::Muted),
                    )
                    .into_any_element()
            }
            VisibleRow::File {
                file_index,
                depth,
                collapsed,
                active_match_count,
            } => {
                let Some(file) = self.files.get(file_index) else {
                    return div().into_any_element();
                };
                let indent = px(8. + depth as f32 * 12.);
                let file_name = file.file_name.clone();
                let parent_dir = if self.tree_view {
                    SharedString::default()
                } else {
                    file.parent_dir.clone()
                };
                let file_icon = FileIcons::get_icon(Path::new(file.relative_path.as_ref()), cx);
                let show_replace = self.show_replace;

                h_flex()
                    .id(("search-file-row", row_index))
                    .group("search-result-row")
                    .w_full()
                    .h(px(24.))
                    .pl(indent)
                    .pr_1p5()
                    .gap_1()
                    .items_center()
                    .cursor_pointer()
                    .when(is_selected, |this| this.bg(selected_bg))
                    .hover(move |style| style.bg(hover_bg))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected_row = Some(row_index);
                        this.toggle_file(file_index, cx);
                    }))
                    .child(
                        Icon::new(if collapsed {
                            IconName::ChevronRight
                        } else {
                            IconName::ChevronDown
                        })
                        .size(IconSize::XSmall)
                        .color(Color::Muted),
                    )
                    .child(match file_icon {
                        Some(path) => Icon::from_path(path)
                            .size(IconSize::XSmall)
                            .color(Color::Muted),
                        None => Icon::new(IconName::FileGeneric)
                            .size(IconSize::XSmall)
                            .color(Color::Muted),
                    })
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1p5()
                            .overflow_hidden()
                            .child(
                                div()
                                    .flex_none()
                                    .max_w(px(170.))
                                    .overflow_hidden()
                                    .child(
                                        Label::new(file_name)
                                            .size(LabelSize::Small)
                                            .weight(FontWeight::MEDIUM)
                                            .color(Color::Default)
                                            .truncate(),
                                    ),
                            )
                            .when(!parent_dir.is_empty(), |this| {
                                this.child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .child(
                                            Label::new(parent_dir)
                                                .size(LabelSize::XSmall)
                                                .color(Color::Muted)
                                                .truncate(),
                                        ),
                                )
                            }),
                    )
                    .child(
                        h_flex()
                            .flex_none()
                            .items_center()
                            .gap_0p5()
                            .when(show_replace, |this| {
                                this.child(
                                    div()
                                        .visible_on_hover("search-result-row")
                                        .child(
                                            IconButton::new(
                                                ("search-replace-file", row_index),
                                                IconName::ReplaceAll,
                                            )
                                            .icon_size(IconSize::XSmall)
                                            .icon_color(Color::Muted)
                                            .tooltip(Tooltip::text("Replace in File"))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.replace_file(file_index, cx);
                                            })),
                                        ),
                                )
                            })
                            .child(
                                div().visible_on_hover("search-result-row").child(
                                    IconButton::new(("search-dismiss-file", row_index), IconName::Close)
                                        .icon_size(IconSize::XSmall)
                                        .icon_color(Color::Muted)
                                        .tooltip(Tooltip::text("Dismiss File"))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.dismiss_file(file_index, cx);
                                        })),
                                ),
                            )
                            .child(
                                div()
                                    .px_1()
                                    .rounded_full()
                                    .bg(colors.element_background)
                                    .child(
                                        Label::new(active_match_count.to_string())
                                            .size(LabelSize::XSmall)
                                            .color(Color::Muted),
                                    ),
                            ),
                    )
                    .into_any_element()
            }
            VisibleRow::Match {
                file_index,
                match_index,
                depth,
            } => {
                let Some(file) = self.files.get(file_index) else {
                    return div().into_any_element();
                };
                let Some(item) = file.matches.get(match_index) else {
                    return div().into_any_element();
                };
                let indent = px(14. + depth as f32 * 12.);
                let line_number = format!("{}", item.row + 1);
                let prefix = item.prefix.clone();
                let matched = item.matched.clone();
                let suffix = item.suffix.clone();
                let show_replace = self.show_replace;
                let replacement_preview = if show_replace {
                    let replacement_text = self.replace_editor.read(cx).text(cx);
                    self.active_query
                        .as_ref()
                        .map(|query| {
                            let with_replacement = query.clone().with_replacement(replacement_text.clone());
                            with_replacement
                                .replacement_for(matched.as_ref(), 0..matched.len())
                                .map(|cow| SharedString::from(cow.into_owned()))
                                .unwrap_or_else(|| SharedString::from(replacement_text))
                        })
                } else {
                    None
                };
                let deleted_bg = cx.theme().status().deleted_background;
                let created_bg = cx.theme().status().created_background;

                h_flex()
                    .id(("search-match-row", row_index))
                    .group("search-result-row")
                    .w_full()
                    .h(px(22.))
                    .pl(indent)
                    .pr_1p5()
                    .gap_1p5()
                    .items_center()
                    .cursor_pointer()
                    .when(is_selected, |this| this.bg(selected_bg))
                    .hover(move |style| style.bg(hover_bg))
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        this.selected_row = Some(row_index);
                        let is_double_click = event.click_count() >= 2;
                        this.open_match(
                            file_index,
                            match_index,
                            !is_double_click,
                            is_double_click,
                            window,
                            cx,
                        );
                        cx.notify();
                    }))
                    .child(
                        div().min_w(px(26.)).flex_none().child(
                            Label::new(line_number)
                                .size(LabelSize::XSmall)
                                .color(Color::Muted),
                        ),
                    )
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .items_center()
                            .when(!prefix.is_empty(), |this| {
                                this.child(
                                    Label::new(prefix)
                                        .size(LabelSize::XSmall)
                                        .color(Color::Muted),
                                )
                            })
                            .child(
                                div()
                                    .flex_none()
                                    .px(px(1.))
                                    .rounded_xs()
                                    .bg(if replacement_preview.is_some() {
                                        deleted_bg
                                    } else {
                                        match_highlight_bg
                                    })
                                    .child(
                                        Label::new(matched)
                                            .size(LabelSize::XSmall)
                                            .weight(FontWeight::SEMIBOLD)
                                            .when(replacement_preview.is_some(), |label| {
                                                label.strikethrough()
                                            })
                                            .color(if replacement_preview.is_some() {
                                                Color::Deleted
                                            } else {
                                                Color::Default
                                            }),
                                    ),
                            )
                            .when_some(
                                replacement_preview.filter(|text| !text.is_empty()),
                                |this, preview| {
                                    this.child(
                                        div()
                                            .flex_none()
                                            .px(px(1.))
                                            .rounded_xs()
                                            .bg(created_bg)
                                            .child(
                                                Label::new(preview)
                                                    .size(LabelSize::XSmall)
                                                    .weight(FontWeight::SEMIBOLD)
                                                    .color(Color::Created),
                                            ),
                                    )
                                },
                            )
                            .when(!suffix.is_empty(), |this| {
                                this.child(
                                    Label::new(suffix)
                                        .size(LabelSize::XSmall)
                                        .color(Color::Muted)
                                        .truncate(),
                                )
                            }),
                    )
                    .child(
                        h_flex()
                            .flex_none()
                            .items_center()
                            .gap_0p5()
                            .when(show_replace, |this| {
                                this.child(
                                    div().visible_on_hover("search-result-row").child(
                                        IconButton::new(
                                            ("search-replace-match", row_index),
                                            IconName::Replace,
                                        )
                                        .icon_size(IconSize::XSmall)
                                        .icon_color(Color::Muted)
                                        .tooltip(Tooltip::text("Replace Match"))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.replace_match(file_index, match_index, cx);
                                        })),
                                    ),
                                )
                            })
                            .child(
                                div().visible_on_hover("search-result-row").child(
                                    IconButton::new(
                                        ("search-dismiss-match", row_index),
                                        IconName::Close,
                                    )
                                    .icon_size(IconSize::XSmall)
                                    .icon_color(Color::Muted)
                                    .tooltip(Tooltip::text("Dismiss Match"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.dismiss_match(file_index, match_index, cx);
                                    })),
                                ),
                            ),
                    )
                    .into_any_element()
            }
        }
    }
}

fn extract_file_results(
    buffer: Entity<Buffer>,
    project: &Entity<Project>,
    ranges: &[Range<Anchor>],
    cx: &mut gpui::AsyncApp,
) -> Option<SearchFileResults> {
    buffer.read_with(cx, |buffer_ref, cx| {
        let file = buffer_ref.file()?;
        let project_path = ProjectPath {
            worktree_id: file.worktree_id(cx),
            path: file.path().clone(),
        };
        let worktree_count = project.read(cx).visible_worktrees(cx).count();
        let rel_str = file.path().as_unix_str();
        let full_relative = if worktree_count > 1 {
            if let Some(worktree) = project.read(cx).worktree_for_id(project_path.worktree_id, cx) {
                format!("{}/{}", worktree.read(cx).root_name_str(), rel_str)
            } else {
                rel_str.to_string()
            }
        } else {
            rel_str.to_string()
        };

        let (parent_dir, file_name) = match full_relative.rsplit_once('/') {
            Some((dir, name)) => (dir.to_string(), name.to_string()),
            None => (String::new(), full_relative.clone()),
        };

        let snapshot = buffer_ref.snapshot();
        let mut matches = Vec::with_capacity(ranges.len());

        for range in ranges {
            let start = range.start.to_point(&snapshot);
            let end = range.end.to_point(&snapshot);
            let line_len = snapshot.line_len(start.row);
            let line_start = language::Point::new(start.row, 0);
            let line_end = language::Point::new(start.row, line_len);
            let line_text: String = snapshot.text_for_range(line_start..line_end).collect();

            let match_start_byte = (start.column as usize).min(line_text.len());
            let match_end_byte = if end.row == start.row {
                (end.column as usize)
                    .min(line_text.len())
                    .max(match_start_byte)
            } else {
                line_text.len()
            };

            let (prefix, matched, suffix) =
                slice_match_snippet(&line_text, match_start_byte, match_end_byte);
            matches.push(SearchMatchEntry {
                range: range.clone(),
                row: start.row,
                start_col: start.column,
                prefix,
                matched,
                suffix,
                dismissed: false,
            });
        }

        matches.sort_by_key(|item| (item.row, item.start_col));

        Some(SearchFileResults {
            buffer: buffer.clone(),
            project_path,
            relative_path: SharedString::from(full_relative),
            file_name: SharedString::from(file_name),
            parent_dir: SharedString::from(parent_dir),
            matches,
            dismissed: false,
        })
    })
}

fn floor_char_boundary(text: &str, mut index: usize) -> usize {
    index = index.min(text.len());
    while index > 0 && !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

fn ceil_char_boundary(text: &str, mut index: usize) -> usize {
    index = index.min(text.len());
    while index < text.len() && !text.is_char_boundary(index) {
        index += 1;
    }
    index
}

fn slice_match_snippet(
    line: &str,
    match_start_byte: usize,
    match_end_byte: usize,
) -> (SharedString, SharedString, SharedString) {
    let start_byte = floor_char_boundary(line, match_start_byte);
    let end_byte = ceil_char_boundary(line, match_end_byte).max(start_byte);

    let raw_prefix = &line[..start_byte];
    let trimmed_prefix = raw_prefix.trim_start();
    let prefix = if trimmed_prefix.chars().count() > MAX_LINE_PREFIX_CHARS {
        let keep_start = trimmed_prefix
            .char_indices()
            .rev()
            .nth(MAX_LINE_PREFIX_CHARS - 1)
            .map(|(idx, _)| idx)
            .unwrap_or(0);
        format!("…{}", &trimmed_prefix[keep_start..])
    } else {
        trimmed_prefix.to_string()
    };

    let raw_match = &line[start_byte..end_byte];
    let matched = if raw_match.chars().count() > MAX_MATCH_DISPLAY_CHARS {
        let cut = raw_match
            .char_indices()
            .nth(MAX_MATCH_DISPLAY_CHARS)
            .map(|(idx, _)| idx)
            .unwrap_or(raw_match.len());
        format!("{}…", &raw_match[..cut])
    } else {
        raw_match.to_string()
    };

    let raw_suffix = &line[end_byte..];
    let suffix = if raw_suffix.chars().count() > MAX_LINE_SUFFIX_CHARS {
        let cut = raw_suffix
            .char_indices()
            .nth(MAX_LINE_SUFFIX_CHARS)
            .map(|(idx, _)| idx)
            .unwrap_or(raw_suffix.len());
        format!("{}…", &raw_suffix[..cut])
    } else {
        raw_suffix.to_string()
    };

    (
        SharedString::from(prefix),
        SharedString::from(matched),
        SharedString::from(suffix),
    )
}

fn apply_replacements_in_buffer(
    buffer: &Entity<Buffer>,
    ranges: &[Range<Anchor>],
    query: &SearchQuery,
    cx: &mut App,
) -> usize {
    let edits: Vec<(Range<Anchor>, Arc<str>)> = {
        let snapshot = buffer.read(cx).snapshot();
        let mut resolved = Vec::new();
        for range in ranges {
            let start_offset = range.start.to_offset(&snapshot);
            let end_offset = range.end.to_offset(&snapshot);
            if end_offset < start_offset {
                continue;
            }
            let start_point = range.start.to_point(&snapshot);
            let end_point = range.end.to_point(&snapshot);
            let line_start_offset = snapshot.point_to_offset(language::Point::new(start_point.row, 0));
            let line_end_point =
                language::Point::new(end_point.row, snapshot.line_len(end_point.row));
            let line_end_offset = snapshot.point_to_offset(line_end_point);
            let line_text: String = snapshot
                .text_for_range(line_start_offset..line_end_offset)
                .collect();
            let hit_start = start_offset.saturating_sub(line_start_offset);
            let hit_end = end_offset
                .saturating_sub(line_start_offset)
                .min(line_text.len());
            let replacement = query
                .replacement_for(&line_text, hit_start..hit_end)
                .map(|cow| cow.into_owned())
                .unwrap_or_else(|| query.replacement().unwrap_or_default().to_string());
            resolved.push((range.clone(), Arc::<str>::from(replacement)));
        }
        resolved
    };

    let count = edits.len();
    if count > 0 {
        buffer.update(cx, |buffer, cx| {
            buffer.edit(edits, None, cx);
        });
    }
    count
}

impl EventEmitter<PanelEvent> for SearchPanel {}

impl Focusable for SearchPanel {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Panel for SearchPanel {
    fn persistent_name() -> &'static str {
        "SearchPanel"
    }

    fn panel_key() -> &'static str {
        SEARCH_PANEL_KEY
    }

    fn activation_focus_handle(&self, cx: &App) -> FocusHandle {
        self.query_editor.focus_handle(cx)
    }

    fn position(&self, _window: &Window, _cx: &App) -> DockPosition {
        self.dock_position
    }

    fn position_is_valid(&self, position: DockPosition) -> bool {
        matches!(position, DockPosition::Left | DockPosition::Right)
    }

    fn set_position(
        &mut self,
        position: DockPosition,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.dock_position != position {
            self.dock_position = position;
            cx.update_global::<settings::SettingsStore, _>(|_, _| {});
            cx.notify();
        }
    }

    fn default_size(&self, _window: &Window, _cx: &App) -> Pixels {
        px(280.)
    }

    fn icon(&self, _window: &Window, _cx: &App) -> Option<IconName> {
        None
    }

    fn icon_tooltip(&self, _window: &Window, _cx: &App) -> Option<&'static str> {
        Some("Search Panel")
    }

    fn toggle_action(&self) -> Box<dyn Action> {
        Box::new(ToggleFocus)
    }

    fn activation_priority(&self) -> u32 {
        4
    }
}

impl Render for SearchPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors();
        let border_variant = colors.border_variant;
        let input_bg = colors.editor_background;
        let (total_matches, total_files) = self.totals();
        let has_query = !self.query_editor.read(cx).text(cx).is_empty();

        let status_label: SharedString = if let Some(error) = &self.error_message {
            error.clone()
        } else if self.is_searching {
            if total_matches > 0 {
                format!("Searching… {total_matches} in {total_files} files").into()
            } else {
                SharedString::from("Searching…")
            }
        } else if has_query {
            let suffix = if self.limit_reached { "+" } else { "" };
            if total_matches == 0 {
                SharedString::from("No results found")
            } else {
                format!("{total_matches}{suffix} results in {total_files} files").into()
            }
        } else {
            SharedString::from("Search across workspace")
        };

        let header = h_flex()
            .debug_selector(|| "search-panel-header".into())
            .w_full()
            .h(ui::Tab::container_height(cx))
            .flex_none()
            .px_2()
            .items_center()
            .justify_between()
            .border_b_1()
            .border_color(colors.border)
            .child(
                Label::new("SEARCH")
                    .size(LabelSize::XSmall)
                    .weight(FontWeight::SEMIBOLD)
                    .color(Color::Muted),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap(px(1.))
                    .child(
                        div().debug_selector(|| "search-panel-btn-tree-view".into()).child(
                            IconButton::new("search-panel-tree-view", IconName::ListTree)
                                .icon_size(IconSize::Small)
                                .toggle_state(self.tree_view)
                                .icon_color(if self.tree_view {
                                    Color::Accent
                                } else {
                                    Color::Muted
                                })
                                .tooltip(|_window, cx| {
                                    Tooltip::for_action(
                                        "Toggle Tree / List View",
                                        &ToggleTreeView,
                                        cx,
                                    )
                                })
                                .on_click(cx.listener(|this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.toggle_tree_view(&ToggleTreeView, window, cx);
                                })),
                        ),
                    )
                    .child(
                        IconButton::new("search-panel-collapse-all", IconName::ListCollapse)
                            .icon_size(IconSize::Small)
                            .icon_color(Color::Muted)
                            .disabled(total_files == 0)
                            .tooltip(|_window, cx| {
                                Tooltip::for_action(
                                    "Collapse / Expand All",
                                    &CollapseAll,
                                    cx,
                                )
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                cx.stop_propagation();
                                this.collapse_all(&CollapseAll, window, cx);
                            })),
                    )
                    .child(
                        IconButton::new("search-panel-clear", IconName::ListX)
                            .icon_size(IconSize::Small)
                            .icon_color(Color::Muted)
                            .disabled(!has_query && self.files.is_empty())
                            .tooltip(|_window, cx| {
                                Tooltip::for_action("Clear Search Results", &ClearResults, cx)
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                cx.stop_propagation();
                                this.clear_results(&ClearResults, window, cx);
                            })),
                    )
                    .child(
                        IconButton::new("search-panel-open-in-editor", IconName::Maximize)
                            .icon_size(IconSize::Small)
                            .icon_color(Color::Muted)
                            .tooltip(|_window, cx| {
                                Tooltip::for_action(
                                    "Open Search in Editor Tab",
                                    &OpenInEditor,
                                    cx,
                                )
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                cx.stop_propagation();
                                this.open_in_editor(&OpenInEditor, window, cx);
                            })),
                    )
                    .child(
                        IconButton::new("search-panel-close", IconName::Close)
                            .icon_size(IconSize::Small)
                            .icon_color(Color::Muted)
                            .tooltip(|_window, cx| {
                                Tooltip::for_action(
                                    "Back to Project Panel",
                                    &ClosePanel,
                                    cx,
                                )
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                cx.stop_propagation();
                                this.close_panel(&ClosePanel, window, cx);
                            })),
                    ),
            );

        let search_controls = v_flex()
            .w_full()
            .flex_none()
            .p_2()
            .gap_1p5()
            .border_b_1()
            .border_color(border_variant)
            .child(
                h_flex()
                    .w_full()
                    .gap_1()
                    .items_center()
                    .child(
                        div()
                            .debug_selector(|| "search-panel-toggle-replace".into())
                            .child(
                                IconButton::new(
                                    "search-panel-replace-chevron",
                                    if self.show_replace {
                                        IconName::ChevronDown
                                    } else {
                                        IconName::ChevronRight
                                    },
                                )
                                .icon_size(IconSize::XSmall)
                                .icon_color(Color::Muted)
                                .tooltip(|_window, cx| {
                                    Tooltip::for_action("Toggle Replace", &ToggleReplace, cx)
                                })
                                .on_click(cx.listener(|this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.toggle_replace(&ToggleReplace, window, cx);
                                })),
                            ),
                    )
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .px_1p5()
                            .py_0p5()
                            .rounded_sm()
                            .border_1()
                            .border_color(border_variant)
                            .bg(input_bg)
                            .items_center()
                            .gap_0p5()
                            .on_action(cx.listener(|this, _: &Confirm, window, cx| {
                                this.schedule_search(false, window, cx);
                            }))
                            .child(div().flex_1().min_w_0().child(self.query_editor.clone()))
                            .child(self.render_option_toggle(
                                "search-opt-case",
                                IconName::CaseSensitive,
                                SearchOptions::CASE_SENSITIVE,
                                "Match Case",
                                cx,
                            ))
                            .child(self.render_option_toggle(
                                "search-opt-word",
                                IconName::WholeWord,
                                SearchOptions::WHOLE_WORD,
                                "Match Whole Word",
                                cx,
                            ))
                            .child(self.render_option_toggle(
                                "search-opt-regex",
                                IconName::Regex,
                                SearchOptions::REGEX,
                                "Use Regular Expression",
                                cx,
                            )),
                    ),
            )
            .when(self.show_replace, |this| {
                this.child(
                    h_flex()
                        .debug_selector(|| "search-panel-replace-row".into())
                        .w_full()
                        .pl(px(20.))
                        .gap_1()
                        .items_center()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .px_1p5()
                                .py_0p5()
                                .rounded_sm()
                                .border_1()
                                .border_color(border_variant)
                                .bg(input_bg)
                                .on_action(cx.listener(|this, _: &Confirm, _window, cx| {
                                    this.replace_all(cx);
                                }))
                                .child(self.replace_editor.clone()),
                        )
                        .child(
                            div()
                                .debug_selector(|| "search-panel-btn-replace-all".into())
                                .child(
                                    IconButton::new("search-panel-replace-all", IconName::ReplaceAll)
                                        .icon_size(IconSize::Small)
                                        .icon_color(Color::Muted)
                                        .disabled(total_matches == 0)
                                        .tooltip(Tooltip::text("Replace All Matches"))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.replace_all(cx);
                                        })),
                                ),
                        ),
                )
            })
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .items_center()
                    .child(
                        div().flex_1().min_w_0().overflow_hidden().child(
                            Label::new(status_label)
                                .size(LabelSize::XSmall)
                                .color(if self.error_message.is_some() {
                                    Color::Error
                                } else {
                                    Color::Muted
                                })
                                .truncate(),
                        ),
                    )
                    .child(
                        div()
                            .debug_selector(|| "search-panel-toggle-filters".into())
                            .child(
                                IconButton::new("search-panel-filters-btn", IconName::Ellipsis)
                                    .icon_size(IconSize::XSmall)
                                    .toggle_state(self.show_filters)
                                    .icon_color(if self.show_filters {
                                        Color::Accent
                                    } else {
                                        Color::Muted
                                    })
                                    .tooltip(|_window, cx| {
                                        Tooltip::for_action(
                                            "Toggle Files to Include / Exclude",
                                            &ToggleFilters,
                                            cx,
                                        )
                                    })
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.toggle_filters(&ToggleFilters, window, cx);
                                    })),
                            ),
                    ),
            )
            .when(self.show_filters, |this| {
                this.child(
                    v_flex()
                        .debug_selector(|| "search-panel-filters-box".into())
                        .w_full()
                        .gap_1()
                        .child(
                            div()
                                .w_full()
                                .px_1p5()
                                .py_0p5()
                                .rounded_sm()
                                .border_1()
                                .border_color(border_variant)
                                .bg(input_bg)
                                .on_action(cx.listener(|this, _: &Confirm, window, cx| {
                                    this.schedule_search(false, window, cx);
                                }))
                                .child(self.include_editor.clone()),
                        )
                        .child(
                            h_flex()
                                .w_full()
                                .gap_1()
                                .items_center()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .px_1p5()
                                        .py_0p5()
                                        .rounded_sm()
                                        .border_1()
                                        .border_color(border_variant)
                                        .bg(input_bg)
                                        .on_action(cx.listener(
                                            |this, _: &Confirm, window, cx| {
                                                this.schedule_search(false, window, cx);
                                            },
                                        ))
                                        .child(self.exclude_editor.clone()),
                                )
                                .child(self.render_option_toggle(
                                    "search-opt-ignored",
                                    IconName::FileIgnored,
                                    SearchOptions::INCLUDE_IGNORED,
                                    "Include Ignored Files",
                                    cx,
                                )),
                        ),
                )
            });

        let row_count = self.visible_rows.len();
        let results_list = div()
            .flex_1()
            .min_h_0()
            .w_full()
            .relative()
            .child(
                uniform_list("search-panel-results", row_count, {
                    cx.processor(|this, range: Range<usize>, _window, cx| {
                        range
                            .map(|row_index| this.render_row(row_index, cx))
                            .collect::<Vec<_>>()
                    })
                })
                .size_full()
                .track_scroll(&self.scroll_handle),
            )
            .custom_scrollbars(
                Scrollbars::new(ScrollAxes::Vertical)
                    .tracked_scroll_handle(&self.scroll_handle)
                    .notify_content(),
                window,
                cx,
            );

        v_flex()
            .id("search-panel")
            .debug_selector(|| "search-panel-root".into())
            .size_full()
            .key_context({
                let mut key_context = KeyContext::new_with_defaults(cx.platform_info().os);
                key_context.add("SearchPanel");
                key_context
            })
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::toggle_replace))
            .on_action(cx.listener(Self::toggle_filters))
            .on_action(cx.listener(Self::toggle_tree_view))
            .on_action(cx.listener(Self::collapse_all))
            .on_action(cx.listener(Self::clear_results))
            .on_action(cx.listener(Self::open_in_editor))
            .on_action(cx.listener(Self::close_panel))
            .child(header)
            .child(search_controls)
            .child(results_list)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TestAppContext, VisualTestContext};
    use serde_json::json;
    use workspace::AppState;

    fn init_test(cx: &mut TestAppContext) -> Arc<AppState> {
        cx.update(|cx| {
            let app_state = AppState::test(cx);
            theme_settings::init(theme::LoadThemes::JustBase, cx);
            editor::init(cx);
            workspace::init(app_state.clone(), cx);
            crate::init(cx);
            app_state
        })
    }

    #[gpui::test]
    async fn test_search_panel_search_filter_tree_and_replace(cx: &mut TestAppContext) {
        let app_state = init_test(cx);
        app_state
            .fs
            .as_fake()
            .insert_tree(
                "/root",
                json!({
                    "src": {
                        "alpha.rs": "fn greet() { println!(\"needle one\"); }\n",
                        "sub": {
                            "beta.rs": "const MSG: &str = \"needle two\";\n"
                        }
                    },
                    "docs": {
                        "notes.md": "documentation needle three\n"
                    }
                }),
            )
            .await;

        let project = Project::test(app_state.fs.clone(), ["/root".as_ref()], cx).await;
        let window = cx.add_window(|window, cx| {
            Workspace::test_new(project.clone(), window, cx)
        });
        let workspace = window.root(cx).unwrap();
        let panel = window
            .update(cx, |_, window, cx| {
                cx.new(|cx| SearchPanel::new(workspace.downgrade(), project.clone(), window, cx))
            })
            .unwrap();
        let mut visual_cx = VisualTestContext::from_window(window.into(), cx);

        panel.update_in(&mut visual_cx, |panel, window, cx| {
            panel
                .query_editor
                .update(cx, |editor, cx| editor.set_text("needle", window, cx));
        });
        visual_cx.background_executor.advance_clock(SEARCH_DEBOUNCE);
        visual_cx.run_until_parked();

        panel.read_with(&visual_cx, |panel, _| {
            assert_eq!(panel.totals(), (3, 3), "should find 3 matches in 3 files");
        });

        // Switch to directory tree view and verify compacted directory nodes appear.
        panel.update_in(&mut visual_cx, |panel, window, cx| {
            panel.toggle_tree_view(&ToggleTreeView, window, cx);
        });
        panel.read_with(&visual_cx, |panel, _| {
            assert!(
                panel
                    .visible_rows
                    .iter()
                    .any(|row| matches!(row, VisibleRow::Directory { display_name, .. } if display_name.as_ref() == "src")),
                "tree view should emit directory rows"
            );
        });

        // Filter to only `src/**` and verify `docs/notes.md` is excluded.
        panel.update_in(&mut visual_cx, |panel, window, cx| {
            panel
                .include_editor
                .update(cx, |editor, cx| editor.set_text("src/**", window, cx));
        });
        visual_cx.background_executor.advance_clock(SEARCH_DEBOUNCE);
        visual_cx.run_until_parked();
        panel.read_with(&visual_cx, |panel, _| {
            assert_eq!(panel.totals(), (2, 2), "include filter should narrow to 2 files");
        });

        // Dismiss the first file, then Replace All should only modify the remaining file.
        let (dismissed_buffer, kept_buffer) = panel.update_in(&mut visual_cx, |panel, window, cx| {
            let first = panel.files[0].buffer.clone();
            let second = panel.files[1].buffer.clone();
            panel.dismiss_file(0, cx);
            panel
                .replace_editor
                .update(cx, |editor, cx| editor.set_text("REPLACED", window, cx));
            panel.replace_all(cx);
            (first, second)
        });
        visual_cx.run_until_parked();

        assert!(
            dismissed_buffer.read_with(&visual_cx, |buffer, _| buffer.text().contains("needle")),
            "dismissed file should remain untouched by Replace All"
        );
        assert!(
            kept_buffer.read_with(&visual_cx, |buffer, _| buffer.text().contains("REPLACED")),
            "non-dismissed file should have match replaced"
        );
    }

    #[gpui::test]
    async fn test_deploy_search_routes_to_search_panel(cx: &mut TestAppContext) {
        let app_state = init_test(cx);
        app_state
            .fs
            .as_fake()
            .insert_tree(
                "/root",
                json!({
                    "src": {
                        "main.rs": "fn needle() {}\n"
                    }
                }),
            )
            .await;

        let project = Project::test(app_state.fs.clone(), ["/root".as_ref()], cx).await;
        let window = cx.add_window(|window, cx| {
            workspace::MultiWorkspace::test_new(project.clone(), window, cx)
        });
        let workspace = window
            .read_with(cx, |mw, _| mw.workspace().clone())
            .unwrap();
        let mut visual_cx = VisualTestContext::from_window(window.into(), cx);

        let panel = workspace.update_in(&mut visual_cx, |workspace, window, cx| {
            let workspace_weak = cx.entity().downgrade();
            let panel = cx.new(|cx| {
                SearchPanel::new(workspace_weak, project.clone(), window, cx)
            });
            workspace.add_panel(panel.clone(), window, cx);
            panel
        });
        visual_cx.run_until_parked();

        workspace.update_in(&mut visual_cx, |workspace, window, cx| {
            workspace.active_pane().focus_handle(cx).focus(window, cx);
        });
        visual_cx.run_until_parked();

        visual_cx.dispatch_action(workspace::DeploySearch {
            query: Some("needle".to_string()),
            replace_enabled: true,
            included_files: Some("src/**".to_string()),
            ..Default::default()
        });
        visual_cx.background_executor.advance_clock(SEARCH_DEBOUNCE);
        visual_cx.run_until_parked();

        workspace.read_with(&visual_cx, |workspace, cx| {
            assert_eq!(
                workspace.left_dock().read(cx).active_panel().map(|p| p.panel_id()),
                Some(panel.entity_id()),
                "Cmd+Shift+F should activate sidebar SearchPanel"
            );
            assert_eq!(
                workspace.active_pane().read(cx).items_len(),
                0,
                "Cmd+Shift+F should not spawn a duplicate Project Search tab"
            );
        });

        panel.read_with(&visual_cx, |panel, cx| {
            assert!(panel.show_replace);
            assert!(panel.show_filters);
            assert_eq!(panel.include_editor.read(cx).text(cx), "src/**");
            assert_eq!(panel.totals(), (1, 1));
        });
    }
}
