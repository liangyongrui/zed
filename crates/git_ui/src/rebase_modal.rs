use editor::Editor;
use git::{
    Oid,
    repository::{RebaseAction, RebasePlanEntry, RebaseStep},
};
use gpui::{
    App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent, Render,
    SharedString, Task, WeakEntity, Window, prelude::*, px,
};
use menu::Cancel;
use notifications::status_toast::StatusToast;
use project::git_store::Repository;
use ui::{
    Button, ButtonSize, ButtonStyle, Color, Divider, Headline, HeadlineSize, Icon, IconButton,
    IconName, IconSize, Label, LabelSize, TintColor, Tooltip, prelude::*,
};
use util::ResultExt as _;
use workspace::{ModalView, Workspace, notifications::DetachAndPromptErr as _};

struct RebaseRowState {
    entry: RebasePlanEntry,
    action: RebaseAction,
    message_editor: Entity<Editor>,
}

pub struct RebaseModal {
    onto_sha: Oid,
    repository: Entity<Repository>,
    workspace: WeakEntity<Workspace>,
    focus_handle: FocusHandle,
    rows: Vec<RebaseRowState>,
    selected_index: usize,
    is_loading: bool,
    load_error: Option<SharedString>,
    _load_task: Option<Task<()>>,
}

impl RebaseModal {
    pub fn open(
        onto_sha: Oid,
        repository: Entity<Repository>,
        workspace: &mut Workspace,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) {
        let workspace_weak = cx.weak_entity();
        workspace.toggle_modal(window, cx, |window, cx| {
            RebaseModal::new(onto_sha, repository, workspace_weak, window, cx)
        });
    }

    pub fn new(
        onto_sha: Oid,
        repository: Entity<Repository>,
        workspace: WeakEntity<Workspace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        let receiver = repository.update(cx, |repo, _| repo.load_rebase_plan(onto_sha.to_string()));
        let load_task = cx.spawn_in(window, async move |this, cx| {
            let result = receiver.await;
            this.update_in(cx, |this, window, cx| {
                this.is_loading = false;
                match result {
                    Ok(Ok(entries)) => {
                        this.set_entries(entries, window, cx);
                    }
                    Ok(Err(error)) => {
                        this.load_error = Some(SharedString::from(error.to_string()));
                    }
                    Err(_) => {
                        this.load_error =
                            Some(SharedString::from("Rebase plan request was cancelled."));
                    }
                }
                cx.notify();
            })
            .ok();
        });

        Self {
            onto_sha,
            repository,
            workspace,
            focus_handle,
            rows: Vec::new(),
            selected_index: 0,
            is_loading: true,
            load_error: None,
            _load_task: Some(load_task),
        }
    }

    pub fn set_entries(
        &mut self,
        entries: Vec<RebasePlanEntry>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.rows = entries
            .into_iter()
            .map(|entry| {
                let summary = entry.summary.clone();
                let message_editor = cx.new(|cx| {
                    let mut editor = Editor::single_line(window, cx);
                    editor.set_text(summary.to_string(), window, cx);
                    editor.set_placeholder_text("New commit message…", window, cx);
                    editor
                });
                RebaseRowState {
                    entry,
                    action: RebaseAction::Pick,
                    message_editor,
                }
            })
            .collect();
        self.selected_index = 0;
        self.is_loading = false;
        self.load_error = None;
        cx.notify();
    }

    pub fn validate_plan(&self) -> Result<(), &'static str> {
        if self.rows.is_empty() {
            return Err("No commits in range to rebase.");
        }
        let first_kept = self
            .rows
            .iter()
            .find(|row| row.action != RebaseAction::Drop);
        match first_kept {
            None => Err("Cannot drop every commit in the rebase plan."),
            Some(row) if matches!(row.action, RebaseAction::Squash | RebaseAction::Fixup) => {
                Err("The first non-dropped commit cannot be Squash or Fixup.")
            }
            Some(_) => Ok(()),
        }
    }

    pub fn set_row_action(&mut self, index: usize, action: RebaseAction, cx: &mut Context<Self>) {
        if let Some(row) = self.rows.get_mut(index) {
            row.action = action;
            cx.notify();
        }
    }

    pub fn cycle_row_action(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(row) = self.rows.get_mut(index) {
            row.action = row.action.next();
            cx.notify();
        }
    }

    pub fn move_row_up(&mut self, index: usize, cx: &mut Context<Self>) {
        if index > 0 && index < self.rows.len() {
            self.rows.swap(index, index - 1);
            if self.selected_index == index {
                self.selected_index = index - 1;
            }
            cx.notify();
        }
    }

    pub fn move_row_down(&mut self, index: usize, cx: &mut Context<Self>) {
        if index + 1 < self.rows.len() {
            self.rows.swap(index, index + 1);
            if self.selected_index == index {
                self.selected_index = index + 1;
            }
            cx.notify();
        }
    }

    fn is_editing_reword_message(&self, window: &Window, cx: &App) -> bool {
        self.rows
            .iter()
            .any(|row| row.message_editor.focus_handle(cx).is_focused(window))
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_editing_reword_message(window, cx) {
            return;
        }
        let key = event.keystroke.key.as_str();
        let alt = event.keystroke.modifiers.alt;
        match key {
            "p" => self.set_row_action(self.selected_index, RebaseAction::Pick, cx),
            "r" => self.set_row_action(self.selected_index, RebaseAction::Reword, cx),
            "e" => self.set_row_action(self.selected_index, RebaseAction::Edit, cx),
            "s" => self.set_row_action(self.selected_index, RebaseAction::Squash, cx),
            "f" => self.set_row_action(self.selected_index, RebaseAction::Fixup, cx),
            "d" => self.set_row_action(self.selected_index, RebaseAction::Drop, cx),
            "up" if alt => self.move_row_up(self.selected_index, cx),
            "down" if alt => self.move_row_down(self.selected_index, cx),
            "up" => {
                if self.selected_index > 0 {
                    self.selected_index -= 1;
                    cx.notify();
                }
            }
            "down" => {
                if self.selected_index + 1 < self.rows.len() {
                    self.selected_index += 1;
                    cx.notify();
                }
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    pub fn start_rebase(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.validate_plan().is_err() {
            return;
        }
        let steps: Vec<RebaseStep> = self
            .rows
            .iter()
            .map(|row| {
                let new_message = if row.action == RebaseAction::Reword {
                    let text = row.message_editor.read(cx).text(cx).trim().to_string();
                    (!text.is_empty()).then(|| SharedString::from(text))
                } else {
                    None
                };
                RebaseStep {
                    action: row.action,
                    sha: row.entry.sha,
                    new_message,
                }
            })
            .collect();

        let onto = self.onto_sha.to_string();
        let short_onto = self.onto_sha.display_short();
        let repo = self.repository.clone();
        let workspace = self.workspace.clone();
        let receiver = repo.update(cx, |repo, cx| repo.start_interactive_rebase(onto, steps, cx));

        cx.spawn(async move |_, cx| {
            receiver.await??;
            workspace
                .update(cx, |workspace, cx| {
                    let toast = StatusToast::new(
                        format!("Interactive rebase onto {short_onto} completed"),
                        cx,
                        |this, _| this,
                    );
                    workspace.toggle_status_toast(toast, cx);
                })
                .log_err();
            anyhow::Ok(())
        })
        .detach_and_prompt_err("Interactive rebase stopped", window, cx, |error, _, _| {
            Some(error.to_string())
        });

        cx.emit(DismissEvent);
    }

    fn cancel(&mut self, _: &Cancel, _window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DismissEvent);
    }
}

fn action_tint(action: RebaseAction) -> TintColor {
    match action {
        RebaseAction::Pick => TintColor::Accent,
        RebaseAction::Reword => TintColor::Warning,
        RebaseAction::Edit => TintColor::Accent,
        RebaseAction::Squash | RebaseAction::Fixup => TintColor::Success,
        RebaseAction::Drop => TintColor::Error,
    }
}

impl EventEmitter<DismissEvent> for RebaseModal {}
impl ModalView for RebaseModal {}

impl Focusable for RebaseModal {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for RebaseModal {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors();
        let status_colors = cx.theme().status();
        let has_pushed = self.rows.iter().any(|row| row.entry.is_pushed);
        let validation = self.validate_plan();
        let row_count = self.rows.len();

        let rows_ui: Vec<AnyElement> = self
            .rows
            .iter()
            .enumerate()
            .map(|(index, row)| {
                let is_selected = self.selected_index == index;
                let is_dropped = row.action == RebaseAction::Drop;
                let is_reword = row.action == RebaseAction::Reword;
                let short_sha = row.entry.sha.display_short();

                v_flex()
                    .w_full()
                    .px_2()
                    .py_1p5()
                    .gap_1()
                    .rounded_sm()
                    .when(is_selected, |this| this.bg(colors.element_selected))
                    .when(!is_selected, |this| {
                        this.hover(|style| style.bg(colors.element_hover))
                    })
                    .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, _, _, cx| {
                        this.selected_index = index;
                        cx.notify();
                    }))
                    .child(
                        h_flex()
                            .w_full()
                            .gap_2()
                            .items_center()
                            .child(
                                Button::new(("rebase-action", index), row.action.label())
                                    .style(ButtonStyle::Tinted(action_tint(row.action)))
                                    .size(ButtonSize::Compact)
                                    .tooltip(Tooltip::text(
                                        "Click to cycle action (or press p/r/e/s/f/d)",
                                    ))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.selected_index = index;
                                        this.cycle_row_action(index, cx);
                                    })),
                            )
                            .child(
                                Label::new(short_sha)
                                    .size(LabelSize::XSmall)
                                    .color(Color::Muted),
                            )
                            .child(
                                div().flex_1().min_w_0().child(
                                    Label::new(row.entry.summary.clone())
                                        .size(LabelSize::Small)
                                        .truncate()
                                        .when(is_dropped, |label| label.strikethrough())
                                        .color(if is_dropped {
                                            Color::Disabled
                                        } else {
                                            Color::Default
                                        }),
                                ),
                            )
                            .child(
                                Label::new(row.entry.author.clone())
                                    .size(LabelSize::XSmall)
                                    .color(Color::Muted),
                            )
                            .child(
                                h_flex()
                                    .gap_0p5()
                                    .flex_shrink_0()
                                    .child(
                                        IconButton::new(("rebase-up", index), IconName::ArrowUp)
                                            .icon_size(IconSize::XSmall)
                                            .disabled(index == 0)
                                            .tooltip(Tooltip::text("Move Commit Earlier (Alt+Up)"))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.move_row_up(index, cx);
                                            })),
                                    )
                                    .child(
                                        IconButton::new(("rebase-down", index), IconName::ArrowDown)
                                            .icon_size(IconSize::XSmall)
                                            .disabled(index + 1 >= row_count)
                                            .tooltip(Tooltip::text("Move Commit Later (Alt+Down)"))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.move_row_down(index, cx);
                                            })),
                                    ),
                            ),
                    )
                    .when(is_reword, |this| {
                        this.child(
                            div()
                                .ml_12()
                                .px_2()
                                .py_1()
                                .rounded_sm()
                                .border_1()
                                .border_color(colors.border_variant)
                                .bg(colors.editor_background)
                                .child(row.message_editor.clone()),
                        )
                    })
                    .into_any_element()
            })
            .collect();

        v_flex()
            .key_context("RebaseModal")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::cancel))
            .on_key_down(cx.listener(Self::handle_key_down))
            .elevation_3(cx)
            .w(px(640.0))
            .max_h(px(520.0))
            .p_3()
            .gap_2()
            .child(
                h_flex()
                    .justify_between()
                    .child(
                        h_flex()
                            .gap_1p5()
                            .child(Icon::new(IconName::GitGraph).size(IconSize::Small).color(Color::Accent))
                            .child(
                                Headline::new(format!(
                                    "Interactive Rebase Onto {}",
                                    self.onto_sha.display_short()
                                ))
                                .size(HeadlineSize::XSmall),
                            ),
                    )
                    .child(
                        Label::new("Keys: p pick · r reword · e edit · s squash · f fixup · d drop")
                            .size(LabelSize::XSmall)
                            .color(Color::Muted),
                    ),
            )
            .when(has_pushed, |this| {
                this.child(
                    h_flex()
                        .px_2p5()
                        .py_1p5()
                        .gap_1p5()
                        .rounded_sm()
                        .bg(status_colors.warning_background)
                        .child(Icon::new(IconName::Warning).size(IconSize::Small).color(Color::Warning))
                        .child(
                            Label::new(
                                "Some commits have already been pushed. Rebasing will rewrite shared history.",
                            )
                            .size(LabelSize::Small)
                            .color(Color::Warning),
                        ),
                )
            })
            .when_some(self.load_error.clone(), |this, error| {
                this.child(
                    Label::new(error)
                        .size(LabelSize::Small)
                        .color(Color::Error),
                )
            })
            .child(
                v_flex()
                    .id("rebase-modal-rows")
                    .flex_1()
                    .min_h(px(120.0))
                    .max_h(px(320.0))
                    .overflow_y_scroll()
                    .gap_0p5()
                    .p_1()
                    .rounded_sm()
                    .border_1()
                    .border_color(colors.border_variant)
                    .bg(colors.surface_background)
                    .when(self.is_loading, |this| {
                        this.child(
                            div().p_3().child(
                                Label::new("Loading commits…")
                                    .size(LabelSize::Small)
                                    .color(Color::Muted),
                            ),
                        )
                    })
                    .when(!self.is_loading && rows_ui.is_empty(), |this| {
                        this.child(
                            div().p_3().child(
                                Label::new("No commits found between target commit and HEAD.")
                                    .size(LabelSize::Small)
                                    .color(Color::Muted),
                            ),
                        )
                    })
                    .children(rows_ui),
            )
            .when_some(validation.err(), |this, error_message| {
                this.child(
                    Label::new(error_message)
                        .size(LabelSize::Small)
                        .color(Color::Error),
                )
            })
            .child(Divider::horizontal())
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("rebase-cancel", "Cancel")
                            .style(ButtonStyle::Subtle)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.cancel(&Cancel, window, cx);
                            })),
                    )
                    .child(
                        Button::new("rebase-start", "Start Rebase")
                            .style(ButtonStyle::Tinted(TintColor::Accent))
                            .disabled(self.is_loading || validation.is_err())
                            .start_icon(Icon::new(IconName::PlayFilled).size(IconSize::XSmall))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.start_rebase(window, cx);
                            })),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fs::FakeFs;
    use gpui::TestAppContext;
    use project::Project;
    use settings::SettingsStore;
    use std::path::Path;
    use std::str::FromStr;
    use util::path;
    use workspace::MultiWorkspace;

    #[gpui::test]
    async fn test_rebase_modal_validation_reorder_and_submit(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let store = SettingsStore::test(cx);
            cx.set_global(store);
            theme_settings::init(theme::LoadThemes::JustBase, cx);
            editor::init(cx);
            language_model::init(cx);
            crate::init(cx);
        });

        let fs = FakeFs::new(cx.executor());
        fs.insert_tree(path!("/project"), serde_json::json!({ ".git": {} }))
            .await;

        let onto_sha = Oid::from_str("2000000000000000000000000000000000000001").unwrap();
        let commit_1 = Oid::from_str("2000000000000000000000000000000000000002").unwrap();
        let commit_2 = Oid::from_str("2000000000000000000000000000000000000003").unwrap();

        fs.with_git_state(Path::new(path!("/project/.git")), false, |state| {
            state.rebase_plan = vec![
                RebasePlanEntry {
                    sha: commit_1,
                    summary: "First commit".into(),
                    author: "Alice".into(),
                    is_pushed: false,
                },
                RebasePlanEntry {
                    sha: commit_2,
                    summary: "Second commit".into(),
                    author: "Bob".into(),
                    is_pushed: true,
                },
            ];
        })
        .unwrap();

        let project = Project::test(fs.clone(), [path!("/project").as_ref()], cx).await;
        let repository = project.read_with(cx, |project, cx| {
            project.active_repository(cx).expect("repo should exist")
        });

        let (multi_workspace, cx) = cx.add_window_view(|window, cx| {
            MultiWorkspace::test_new(project.clone(), window, cx)
        });
        let workspace_weak =
            multi_workspace.read_with(&*cx, |mw, _| mw.workspace().downgrade());

        let modal = cx.new_window_entity(|window, cx| {
            RebaseModal::new(onto_sha, repository.clone(), workspace_weak, window, cx)
        });
        cx.run_until_parked();

        modal.update_in(cx, |modal, window, cx| {
            assert_eq!(modal.rows.len(), 2);
            assert!(modal.validate_plan().is_ok());

            // Squash as first non-dropped commit is invalid.
            modal.set_row_action(0, RebaseAction::Squash, cx);
            assert!(modal.validate_plan().is_err());

            // Dropping all commits is invalid.
            modal.set_row_action(0, RebaseAction::Drop, cx);
            modal.set_row_action(1, RebaseAction::Drop, cx);
            assert!(modal.validate_plan().is_err());

            // Reorder (swap 0 and 1), then Reword first & Fixup second.
            modal.set_row_action(0, RebaseAction::Fixup, cx);
            modal.set_row_action(1, RebaseAction::Reword, cx);
            modal.move_row_up(1, cx);
            assert_eq!(modal.rows[0].entry.sha, commit_2);
            assert_eq!(modal.rows[1].entry.sha, commit_1);
            assert!(modal.validate_plan().is_ok());

            modal.rows[0].message_editor.update(cx, |editor, cx| {
                editor.set_text("Reworded commit message", window, cx);
            });
            modal.start_rebase(window, cx);
        });
        cx.run_until_parked();

        fs.with_git_state(Path::new(path!("/project/.git")), false, |state| {
            let started = state.started_rebases.lock();
            assert_eq!(started.len(), 1);
            assert_eq!(started[0].0, onto_sha.to_string());
            assert_eq!(
                started[0].1,
                vec![
                    RebaseStep {
                        action: RebaseAction::Reword,
                        sha: commit_2,
                        new_message: Some("Reworded commit message".into()),
                    },
                    RebaseStep {
                        action: RebaseAction::Fixup,
                        sha: commit_1,
                        new_message: None,
                    },
                ]
            );
        })
        .unwrap();
    }
}
