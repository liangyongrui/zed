use std::ops::Range;

use editor::{Editor, EditorEvent, MultiBuffer, scroll::Autoscroll};
use git::repository::{ConflictStages, RepoPath};
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyContext, Render, SharedString,
    Subscription, WeakEntity, Window, actions, point, prelude::*, px,
};
use language::{Buffer, Capability, ToOffset as _, ToPoint as _};
use notifications::status_toast::StatusToast;
use project::{
    ConflictRegion, ConflictSet, Project,
    git_store::{Repository, RepositoryId},
};
use ui::{Color, Divider, Icon, IconName, IconSize, Label, LabelSize, TintColor, Tooltip, prelude::*};
use util::ResultExt as _;
use workspace::{
    Item, Workspace,
    item::{ItemEvent, TabContentParams},
    notifications::DetachAndPromptErr as _,
};

actions!(
    merge_view,
    [
        /// Opens the 3-way merge view for the active conflicted file.
        OpenMergeView,
        /// Jumps to the next merge conflict in the 3-way merge view.
        NextConflict,
        /// Jumps to the previous merge conflict in the 3-way merge view.
        PrevConflict,
    ]
);

pub struct MergeView {
    project: Entity<Project>,
    repository: Entity<Repository>,
    repository_id: RepositoryId,
    workspace: WeakEntity<Workspace>,
    repo_path: RepoPath,
    result_buffer: Entity<Buffer>,
    conflict_set: Entity<ConflictSet>,
    ours_editor: Entity<Editor>,
    result_editor: Entity<Editor>,
    theirs_editor: Entity<Editor>,
    focus_handle: FocusHandle,
    current_conflict_index: usize,
    syncing_scroll: bool,
    _subscriptions: Vec<Subscription>,
}

impl MergeView {
    pub fn open(
        repo_path: RepoPath,
        repository: Entity<Repository>,
        workspace: &mut Workspace,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) {
        let repository_id = repository.read(cx).id;
        let existing = workspace
            .active_pane()
            .read(cx)
            .items_of_type::<MergeView>()
            .find(|item| {
                let view = item.read(cx);
                view.repository_id == repository_id && view.repo_path == repo_path
            });
        if let Some(existing) = existing {
            workspace.activate_item(&existing, true, true, window, cx);
            return;
        }

        let Some(project_path) = repository.read(cx).repo_path_to_project_path(&repo_path, cx)
        else {
            return;
        };

        let project = workspace.project().clone();
        let git_store = project.read(cx).git_store().clone();
        let buffer_task = project.update(cx, |project, cx| project.open_buffer(project_path, cx));
        let stages_rx =
            repository.update(cx, |repo, _| repo.load_conflict_stages(repo_path.clone()));
        let workspace_weak = cx.weak_entity();

        cx.spawn_in(window, async move |workspace, cx| {
            let result_buffer = buffer_task.await?;
            let conflict_set = git_store
                .update(cx, |git_store, cx| {
                    git_store.open_conflict_set(result_buffer.clone(), cx)
                })
                .await;
            let stages = stages_rx.await.ok().and_then(Result::ok).unwrap_or_default();

            workspace.update_in(cx, |workspace, window, cx| {
                let merge_view = cx.new(|cx| {
                    MergeView::new(
                        project,
                        repository,
                        workspace_weak,
                        repo_path,
                        result_buffer,
                        conflict_set,
                        stages,
                        window,
                        cx,
                    )
                });
                workspace.add_item_to_center(Box::new(merge_view), window, cx);
            })?;

            anyhow::Ok(())
        })
        .detach_and_prompt_err("Failed to open 3-way merge view", window, cx, |error, _, _| {
            Some(error.to_string())
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new(
        project: Entity<Project>,
        repository: Entity<Repository>,
        workspace: WeakEntity<Workspace>,
        repo_path: RepoPath,
        result_buffer: Entity<Buffer>,
        conflict_set: Entity<ConflictSet>,
        stages: ConflictStages,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let repository_id = repository.read(cx).id;
        let language = result_buffer.read(cx).language().cloned();
        let (fallback_ours, fallback_theirs) =
            reconstruct_sides_from_buffer(&result_buffer, &conflict_set, cx);
        let ours_text = stages.ours.unwrap_or(fallback_ours);
        let theirs_text = stages.theirs.unwrap_or(fallback_theirs);

        let ours_buffer = cx.new(|cx| {
            let mut buffer = Buffer::local(ours_text, cx);
            buffer.set_capability(Capability::ReadOnly, cx);
            if let Some(language) = language.clone() {
                buffer.set_language(Some(language), cx);
            }
            buffer
        });
        let theirs_buffer = cx.new(|cx| {
            let mut buffer = Buffer::local(theirs_text, cx);
            buffer.set_capability(Capability::ReadOnly, cx);
            if let Some(language) = language {
                buffer.set_language(Some(language), cx);
            }
            buffer
        });

        let ours_multibuffer = cx.new(|cx| MultiBuffer::singleton(ours_buffer, cx));
        let result_multibuffer = cx.new(|cx| MultiBuffer::singleton(result_buffer.clone(), cx));
        let theirs_multibuffer = cx.new(|cx| MultiBuffer::singleton(theirs_buffer, cx));

        let ours_editor = cx.new(|cx| {
            let mut editor = Editor::for_multibuffer(ours_multibuffer, None, window, cx);
            editor.set_read_only(true);
            editor.set_show_code_actions(false, cx);
            editor
        });
        let result_editor = cx.new(|cx| {
            Editor::for_multibuffer(result_multibuffer, Some(project.clone()), window, cx)
        });
        let theirs_editor = cx.new(|cx| {
            let mut editor = Editor::for_multibuffer(theirs_multibuffer, None, window, cx);
            editor.set_read_only(true);
            editor.set_show_code_actions(false, cx);
            editor
        });

        let mut subscriptions = Vec::new();
        subscriptions.push(cx.subscribe(&conflict_set, |this, _, _, cx| {
            let len = this.conflict_set.read(cx).snapshot().conflicts.len();
            if len == 0 {
                this.current_conflict_index = 0;
            } else if this.current_conflict_index >= len {
                this.current_conflict_index = len - 1;
            }
            cx.notify();
        }));
        subscriptions.push(cx.observe(&result_buffer, |_, _, cx| {
            cx.notify();
        }));

        for (source_idx, source_editor) in [&ours_editor, &result_editor, &theirs_editor]
            .into_iter()
            .enumerate()
        {
            subscriptions.push(cx.subscribe_in(
                source_editor,
                window,
                move |this, _, event: &EditorEvent, window, cx| {
                    if let EditorEvent::ScrollPositionChanged { local: true, .. } = event {
                        this.sync_scroll_from(source_idx, window, cx);
                    }
                },
            ));
        }

        let focus_handle = cx.focus_handle();
        Self {
            project,
            repository,
            repository_id,
            workspace,
            repo_path,
            result_buffer,
            conflict_set,
            ours_editor,
            result_editor,
            theirs_editor,
            focus_handle,
            current_conflict_index: 0,
            syncing_scroll: false,
            _subscriptions: subscriptions,
        }
    }

    fn sync_scroll_from(
        &mut self,
        source_idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.syncing_scroll {
            return;
        }
        self.syncing_scroll = true;
        let editors = [
            self.ours_editor.clone(),
            self.result_editor.clone(),
            self.theirs_editor.clone(),
        ];
        let source_y = editors[source_idx].update(cx, |editor, cx| editor.scroll_position(cx).y);
        for (idx, editor) in editors.iter().enumerate() {
            if idx == source_idx {
                continue;
            }
            editor.update(cx, |editor, cx| {
                let current_x = editor.scroll_position(cx).x;
                editor.set_scroll_position(point(current_x, source_y), window, cx);
            });
        }
        self.syncing_scroll = false;
    }

    fn conflicts(&self, cx: &App) -> Vec<ConflictRegion> {
        self.conflict_set.read(cx).snapshot().conflicts.to_vec()
    }

    pub fn accept_ours_for_conflict(&mut self, index: usize, cx: &mut Context<Self>) {
        let conflicts = self.conflicts(cx);
        let Some(conflict) = conflicts.get(index).cloned() else {
            return;
        };
        let ours = conflict.ours.clone();
        conflict.resolve(self.result_buffer.clone(), &[ours], cx);
        cx.notify();
    }

    pub fn accept_theirs_for_conflict(&mut self, index: usize, cx: &mut Context<Self>) {
        let conflicts = self.conflicts(cx);
        let Some(conflict) = conflicts.get(index).cloned() else {
            return;
        };
        let theirs = conflict.theirs.clone();
        conflict.resolve(self.result_buffer.clone(), &[theirs], cx);
        cx.notify();
    }

    pub fn accept_both_for_conflict(&mut self, index: usize, cx: &mut Context<Self>) {
        let conflicts = self.conflicts(cx);
        let Some(conflict) = conflicts.get(index).cloned() else {
            return;
        };
        let ours = conflict.ours.clone();
        let theirs = conflict.theirs.clone();
        conflict.resolve(self.result_buffer.clone(), &[ours, theirs], cx);
        cx.notify();
    }

    pub fn accept_all_ours(&mut self, cx: &mut Context<Self>) {
        let conflicts = self.conflicts(cx);
        for conflict in conflicts.into_iter().rev() {
            let ours = conflict.ours.clone();
            conflict.resolve(self.result_buffer.clone(), &[ours], cx);
        }
        cx.notify();
    }

    pub fn accept_all_theirs(&mut self, cx: &mut Context<Self>) {
        let conflicts = self.conflicts(cx);
        for conflict in conflicts.into_iter().rev() {
            let theirs = conflict.theirs.clone();
            conflict.resolve(self.result_buffer.clone(), &[theirs], cx);
        }
        cx.notify();
    }

    fn jump_to_conflict(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let conflicts = self.conflicts(cx);
        if conflicts.is_empty() {
            return;
        }
        let target_idx = index % conflicts.len();
        self.current_conflict_index = target_idx;
        let conflict = &conflicts[target_idx];
        let start_point = {
            let snapshot = self.result_buffer.read(cx).snapshot();
            conflict.range.start.to_point(&snapshot)
        };
        self.result_editor.update(cx, |editor, cx| {
            editor.change_selections(Default::default(), window, cx, |selections| {
                selections.select_ranges([start_point..start_point]);
            });
            editor.request_autoscroll(Autoscroll::center(), cx);
        });
        cx.notify();
    }

    fn next_conflict(&mut self, _: &NextConflict, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.conflicts(cx).len();
        if count == 0 {
            return;
        }
        let next = (self.current_conflict_index + 1) % count;
        self.jump_to_conflict(next, window, cx);
    }

    fn prev_conflict(&mut self, _: &PrevConflict, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.conflicts(cx).len();
        if count == 0 {
            return;
        }
        let prev = if self.current_conflict_index == 0 {
            count - 1
        } else {
            self.current_conflict_index - 1
        };
        self.jump_to_conflict(prev, window, cx);
    }

    pub fn mark_resolved_and_stage(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let project = self.project.clone();
        let buffer = self.result_buffer.clone();
        let repository = self.repository.clone();
        let repo_path = self.repo_path.clone();
        let workspace = self.workspace.clone();
        let display_path = repo_path.as_unix_str().to_string();

        cx.spawn_in(window, async move |_, cx| {
            let save_task = project.update(cx, |project, cx| project.save_buffer(buffer, cx));
            save_task.await?;
            let stage_task =
                repository.update(cx, |repo, cx| repo.stage_entries(vec![repo_path], cx));
            stage_task.await?;

            workspace
                .update(cx, |workspace, cx| {
                    let toast = StatusToast::new(
                        format!("Marked {display_path} resolved and staged"),
                        cx,
                        |this, _| this,
                    );
                    workspace.toggle_status_toast(toast, cx);
                })
                .log_err();
            anyhow::Ok(())
        })
        .detach_and_prompt_err(
            "Failed to save and stage resolved file",
            window,
            cx,
            |error, _, _| Some(error.to_string()),
        );
    }
}

fn reconstruct_sides_from_buffer(
    buffer: &Entity<Buffer>,
    conflict_set: &Entity<ConflictSet>,
    cx: &App,
) -> (String, String) {
    let snapshot = buffer.read(cx).snapshot();
    let conflicts = conflict_set.read(cx).snapshot().conflicts.clone();
    let full_text = snapshot.text();
    if conflicts.is_empty() {
        return (full_text.clone(), full_text);
    }

    let build_side = |pick_ours: bool| -> String {
        let mut output = String::with_capacity(full_text.len());
        let mut cursor = 0usize;
        for conflict in conflicts.iter() {
            let outer_start = conflict.range.start.to_offset(&snapshot);
            let outer_end = conflict.range.end.to_offset(&snapshot);
            let range: &Range<language::Anchor> = if pick_ours {
                &conflict.ours
            } else {
                &conflict.theirs
            };
            if outer_start >= cursor && outer_start <= full_text.len() {
                output.push_str(&full_text[cursor..outer_start]);
            }
            for chunk in snapshot.text_for_range(range.clone()) {
                output.push_str(chunk);
            }
            cursor = outer_end.min(full_text.len());
        }
        if cursor <= full_text.len() {
            output.push_str(&full_text[cursor..]);
        }
        output
    };

    (build_side(true), build_side(false))
}

impl EventEmitter<ItemEvent> for MergeView {}

impl Focusable for MergeView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Item for MergeView {
    type Event = ItemEvent;

    fn tab_icon(&self, _window: &Window, _cx: &App) -> Option<Icon> {
        Some(Icon::new(IconName::GitBranch))
    }

    fn tab_content_text(&self, _detail: usize, _cx: &App) -> SharedString {
        let file_name = self
            .repo_path
            .as_std_path()
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.repo_path.as_unix_str().to_string());
        SharedString::from(format!("{file_name} (Merge)"))
    }

    fn tab_content(&self, params: TabContentParams, _window: &Window, cx: &App) -> AnyElement {
        Label::new(self.tab_content_text(0, cx))
            .color(if params.selected {
                Color::Default
            } else {
                Color::Muted
            })
            .into_any_element()
    }

    fn is_dirty(&self, cx: &App) -> bool {
        self.result_buffer.read(cx).is_dirty()
    }

    fn has_deleted_file(&self, _cx: &App) -> bool {
        false
    }

    fn show_toolbar(&self) -> bool {
        false
    }

    fn to_item_events(_event: &Self::Event, _f: &mut dyn FnMut(ItemEvent)) {}
}

impl Render for MergeView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors();
        let status_colors = cx.theme().status();
        let conflicts = self.conflicts(cx);
        let conflict_count = conflicts.len();
        let all_resolved = conflict_count == 0;
        let path_label = self.repo_path.as_unix_str().to_string();

        let status_badge = if all_resolved {
            h_flex()
                .px_2()
                .py_0p5()
                .rounded_sm()
                .bg(status_colors.created_background)
                .gap_1()
                .child(Icon::new(IconName::Check).size(IconSize::XSmall).color(Color::Success))
                .child(
                    Label::new("All conflicts resolved")
                        .size(LabelSize::Small)
                        .color(Color::Success),
                )
        } else {
            h_flex()
                .px_2()
                .py_0p5()
                .rounded_sm()
                .bg(status_colors.conflict_background)
                .gap_1()
                .child(Icon::new(IconName::Warning).size(IconSize::XSmall).color(Color::Conflict))
                .child(
                    Label::new(format!(
                        "{conflict_count} conflict{} remaining",
                        if conflict_count == 1 { "" } else { "s" }
                    ))
                    .size(LabelSize::Small)
                    .color(Color::Conflict),
                )
        };

        let left_action_buttons: Vec<AnyElement> = conflicts
            .iter()
            .enumerate()
            .map(|(index, conflict)| {
                let ours_label = conflict.ours_branch_name.clone();
                div()
                    .debug_selector(move || format!("merge-view-use-ours-{index}"))
                    .child(
                        Button::new(("merge-use-ours", index), "»")
                            .style(ButtonStyle::Subtle)
                            .size(ButtonSize::Compact)
                            .tooltip(Tooltip::text(format!(
                                "Accept Ours ({ours_label}) for Conflict #{}",
                                index + 1
                            )))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.accept_ours_for_conflict(index, cx);
                            })),
                    )
                    .into_any_element()
            })
            .collect();

        let right_action_buttons: Vec<AnyElement> = conflicts
            .iter()
            .enumerate()
            .map(|(index, conflict)| {
                let theirs_label = conflict.theirs_branch_name.clone();
                v_flex()
                    .gap_0p5()
                    .items_center()
                    .child(
                        div()
                            .debug_selector(move || format!("merge-view-use-theirs-{index}"))
                            .child(
                                Button::new(("merge-use-theirs", index), "«")
                                    .style(ButtonStyle::Subtle)
                                    .size(ButtonSize::Compact)
                                    .tooltip(Tooltip::text(format!(
                                        "Accept Theirs ({theirs_label}) for Conflict #{}",
                                        index + 1
                                    )))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.accept_theirs_for_conflict(index, cx);
                                    })),
                            ),
                    )
                    .child(
                        Button::new(("merge-use-both", index), "⊕")
                            .style(ButtonStyle::Subtle)
                            .size(ButtonSize::Compact)
                            .tooltip(Tooltip::text(format!(
                                "Accept Both for Conflict #{}",
                                index + 1
                            )))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.accept_both_for_conflict(index, cx);
                            })),
                    )
                    .into_any_element()
            })
            .collect();

        let key_context = KeyContext::parse("MergeView").unwrap_or_default();

        v_flex()
            .key_context(key_context)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::next_conflict))
            .on_action(cx.listener(Self::prev_conflict))
            .size_full()
            .bg(colors.editor_background)
            .child(
                h_flex()
                    .w_full()
                    .px_3()
                    .py_1p5()
                    .gap_2()
                    .justify_between()
                    .border_b_1()
                    .border_color(colors.border_variant)
                    .bg(colors.toolbar_background)
                    .child(
                        h_flex()
                            .gap_2()
                            .min_w_0()
                            .child(Icon::new(IconName::GitBranch).size(IconSize::Small).color(Color::Muted))
                            .child(
                                Label::new(path_label)
                                    .size(LabelSize::Small)
                                    .weight(gpui::FontWeight::MEDIUM)
                                    .truncate(),
                            )
                            .child(status_badge),
                    )
                    .child(
                        h_flex()
                            .gap_1()
                            .flex_shrink_0()
                            .child(
                                Button::new("merge-prev-conflict", "Prev")
                                    .style(ButtonStyle::Subtle)
                                    .size(ButtonSize::Compact)
                                    .disabled(all_resolved)
                                    .start_icon(Icon::new(IconName::ChevronLeft).size(IconSize::XSmall))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.prev_conflict(&PrevConflict, window, cx);
                                    })),
                            )
                            .child(
                                Button::new("merge-next-conflict", "Next")
                                    .style(ButtonStyle::Subtle)
                                    .size(ButtonSize::Compact)
                                    .disabled(all_resolved)
                                    .end_icon(Icon::new(IconName::ChevronRight).size(IconSize::XSmall))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.next_conflict(&NextConflict, window, cx);
                                    })),
                            )
                            .child(Divider::vertical())
                            .child(
                                Button::new("merge-accept-all-ours", "Accept All Ours")
                                    .style(ButtonStyle::Subtle)
                                    .size(ButtonSize::Compact)
                                    .disabled(all_resolved)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.accept_all_ours(cx);
                                    })),
                            )
                            .child(
                                Button::new("merge-accept-all-theirs", "Accept All Theirs")
                                    .style(ButtonStyle::Subtle)
                                    .size(ButtonSize::Compact)
                                    .disabled(all_resolved)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.accept_all_theirs(cx);
                                    })),
                            )
                            .child(Divider::vertical())
                            .child(
                                div()
                                    .debug_selector(|| "merge-view-mark-resolved".into())
                                    .child(
                                        Button::new("merge-mark-resolved", "Mark Resolved & Stage")
                                            .style(ButtonStyle::Tinted(TintColor::Accent))
                                            .size(ButtonSize::Compact)
                                            .disabled(!all_resolved)
                                            .start_icon(
                                                Icon::new(IconName::Check).size(IconSize::XSmall),
                                            )
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.mark_resolved_and_stage(window, cx);
                                            })),
                                    ),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(
                                h_flex()
                                    .px_2p5()
                                    .py_1()
                                    .border_b_1()
                                    .border_color(colors.border_variant)
                                    .bg(status_colors.created_background.opacity(0.45))
                                    .child(
                                        Label::new("OURS (Current / HEAD)")
                                            .size(LabelSize::XSmall)
                                            .weight(gpui::FontWeight::SEMIBOLD)
                                            .color(Color::Default),
                                    ),
                            )
                            .child(div().flex_1().min_h_0().child(self.ours_editor.clone())),
                    )
                    .child(
                        v_flex()
                            .w(px(34.0))
                            .h_full()
                            .flex_shrink_0()
                            .items_center()
                            .pt_8()
                            .gap_2()
                            .border_x_1()
                            .border_color(colors.border_variant)
                            .bg(colors.surface_background)
                            .children(left_action_buttons),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(
                                h_flex()
                                    .px_2p5()
                                    .py_1()
                                    .border_b_1()
                                    .border_color(colors.border_variant)
                                    .bg(colors.elevated_surface_background)
                                    .child(
                                        Label::new("RESULT (Editable)")
                                            .size(LabelSize::XSmall)
                                            .weight(gpui::FontWeight::SEMIBOLD)
                                            .color(Color::Accent),
                                    ),
                            )
                            .child(div().flex_1().min_h_0().child(self.result_editor.clone())),
                    )
                    .child(
                        v_flex()
                            .w(px(34.0))
                            .h_full()
                            .flex_shrink_0()
                            .items_center()
                            .pt_8()
                            .gap_2()
                            .border_x_1()
                            .border_color(colors.border_variant)
                            .bg(colors.surface_background)
                            .children(right_action_buttons),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(
                                h_flex()
                                    .px_2p5()
                                    .py_1()
                                    .border_b_1()
                                    .border_color(colors.border_variant)
                                    .bg(status_colors.modified_background.opacity(0.45))
                                    .child(
                                        Label::new("THEIRS (Incoming)")
                                            .size(LabelSize::XSmall)
                                            .weight(gpui::FontWeight::SEMIBOLD)
                                            .color(Color::Default),
                                    ),
                            )
                            .child(div().flex_1().min_h_0().child(self.theirs_editor.clone())),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fs::FakeFs;
    use git::repository::ConflictStages;
    use git::status::{UnmergedStatus, UnmergedStatusCode};
    use gpui::TestAppContext;
    use project::Project;
    use settings::SettingsStore;
    use std::path::Path;
    use util::path;
    use workspace::MultiWorkspace;

    #[gpui::test]
    async fn test_merge_view_resolves_conflicts_and_stages_file(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let store = SettingsStore::test(cx);
            cx.set_global(store);
            theme_settings::init(theme::LoadThemes::JustBase, cx);
            editor::init(cx);
            language_model::init(cx);
            crate::init(cx);
        });

        let conflict_content = "top\n<<<<<<< HEAD\nours line\n=======\ntheirs line\n>>>>>>> feature\nbottom\n";
        let fs = FakeFs::new(cx.executor());
        fs.insert_tree(
            path!("/project"),
            serde_json::json!({
                ".git": {},
                "conflict.txt": conflict_content,
            }),
        )
        .await;

        let repo_path = RepoPath::new("conflict.txt").unwrap();
        fs.with_git_state(Path::new(path!("/project/.git")), true, |state| {
            state.unmerged_paths.insert(
                repo_path.clone(),
                UnmergedStatus {
                    first_head: UnmergedStatusCode::Updated,
                    second_head: UnmergedStatusCode::Updated,
                },
            );
            state.conflict_stages.insert(
                repo_path.clone(),
                ConflictStages {
                    ancestor: Some("top\nbase line\nbottom\n".to_string()),
                    ours: Some("top\nours line\nbottom\n".to_string()),
                    theirs: Some("top\ntheirs line\nbottom\n".to_string()),
                },
            );
        })
        .unwrap();

        let project = Project::test(fs.clone(), [path!("/project").as_ref()], cx).await;
        let repository = project.read_with(cx, |project, cx| {
            project.active_repository(cx).expect("repo should exist")
        });

        let (multi_workspace, cx) = cx.add_window_view(|window, cx| {
            MultiWorkspace::test_new(project.clone(), window, cx)
        });
        let workspace = multi_workspace.read_with(&*cx, |mw, _| mw.workspace().clone());

        workspace.update_in(cx, |workspace, window, cx| {
            MergeView::open(repo_path.clone(), repository.clone(), workspace, window, cx);
        });
        cx.run_until_parked();

        let merge_view = workspace.read_with(&*cx, |workspace, cx| {
            workspace
                .active_pane()
                .read(cx)
                .items_of_type::<MergeView>()
                .next()
                .expect("MergeView should be opened in active pane")
        });

        merge_view.read_with(&*cx, |view, cx| {
            assert_eq!(view.conflicts(cx).len(), 1);
            assert_eq!(
                view.ours_editor.read(cx).text(cx),
                "top\nours line\nbottom\n"
            );
            assert_eq!(
                view.theirs_editor.read(cx).text(cx),
                "top\ntheirs line\nbottom\n"
            );
        });

        merge_view.update_in(cx, |view, _window, cx| {
            view.accept_ours_for_conflict(0, cx);
        });
        cx.run_until_parked();

        merge_view.update_in(cx, |view, window, cx| {
            assert_eq!(view.conflicts(cx).len(), 0);
            view.mark_resolved_and_stage(window, cx);
        });
        cx.run_until_parked();

        merge_view.read_with(&*cx, |view, cx| {
            assert_eq!(view.result_buffer.read(cx).text(), "top\nours line\nbottom\n");
            assert_eq!(view.conflicts(cx).len(), 0);
        });
    }
}
