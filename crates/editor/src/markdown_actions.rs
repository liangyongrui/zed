use super::*;

impl Editor {
    pub fn toggle_markdown_block_quote(
        &mut self,
        _: &ToggleBlockQuote,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.manipulate_mutable_lines_in_markdown(window, cx, |lines| {
            let all_lines_quoted = lines.iter().all(|line| line.starts_with('>'));

            for line in lines.iter_mut() {
                let stripped_line = match line.strip_prefix("> ").or_else(|| line.strip_prefix('>'))
                {
                    Some(rest) => rest.to_string(),
                    None => line.to_string(),
                };

                *line = if all_lines_quoted {
                    Cow::Owned(stripped_line)
                } else if stripped_line.trim().is_empty() {
                    Cow::Borrowed(">")
                } else {
                    Cow::Owned(format!("> {stripped_line}"))
                };
            }
        });
    }

    pub fn toggle_markdown_bold(
        &mut self,
        _: &ToggleBold,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_markdown_inline_marker("**", window, cx);
    }

    pub fn toggle_markdown_italic(
        &mut self,
        _: &ToggleItalic,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_markdown_inline_marker("*", window, cx);
    }

    pub fn toggle_markdown_strikethrough(
        &mut self,
        _: &ToggleStrikethrough,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_markdown_inline_marker("~~", window, cx);
    }

    pub fn toggle_markdown_inline_code(
        &mut self,
        _: &ToggleInlineCode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_markdown_inline_marker("`", window, cx);
    }

    pub fn insert_markdown_link(
        &mut self,
        _: &InsertLink,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_in_markdown_language(cx) || self.read_only(cx) {
            return;
        }

        let clipboard_url = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .map(|text| text.trim().to_string())
            .filter(|text| is_markdown_url(text));

        self.transact(window, cx, |editor, window, cx| {
            let display_snapshot = editor.display_snapshot(cx);
            let snapshot = editor.buffer.read(cx).snapshot(cx);
            let selections: Vec<_> = editor
                .selections
                .all::<MultiBufferOffset>(&display_snapshot)
                .into_iter()
                .map(|selection| (selection.start.min(selection.end), selection.start.max(selection.end)))
                .collect();

            let mut edits: Vec<(Range<MultiBufferOffset>, String)> = Vec::new();
            let mut new_selection_ranges: Vec<Range<MultiBufferOffset>> = Vec::new();
            let mut delta: isize = 0;

            for (start, end) in selections {
                let selected_text: String = snapshot.text_for_range(start..end).collect();
                let old_len = end.0.saturating_sub(start.0) as isize;
                let adjusted_start = (start.0 as isize + delta) as usize;

                let (replacement, cursor_range) = match (&clipboard_url, selected_text.is_empty()) {
                    (Some(url), false) => {
                        let replaced = format!("[{selected_text}]({url})");
                        let end_pos = adjusted_start + replaced.len();
                        (replaced, MultiBufferOffset(end_pos)..MultiBufferOffset(end_pos))
                    }
                    (Some(url), true) => {
                        let replaced = format!("[]({url})");
                        let label_pos = adjusted_start + 1;
                        (
                            replaced,
                            MultiBufferOffset(label_pos)..MultiBufferOffset(label_pos),
                        )
                    }
                    (None, false) => {
                        let replaced = format!("[{selected_text}]()");
                        let url_pos = adjusted_start + selected_text.len() + 3;
                        (
                            replaced,
                            MultiBufferOffset(url_pos)..MultiBufferOffset(url_pos),
                        )
                    }
                    (None, true) => {
                        let replaced = "[]()".to_string();
                        let label_pos = adjusted_start + 1;
                        (
                            replaced,
                            MultiBufferOffset(label_pos)..MultiBufferOffset(label_pos),
                        )
                    }
                };

                delta += replacement.len() as isize - old_len;
                edits.push((start..end, replacement));
                new_selection_ranges.push(cursor_range);
            }

            if !edits.is_empty() {
                editor.edit(edits, cx);
                editor.change_selections(SelectionEffects::default(), window, cx, |selections| {
                    selections.select_ranges(new_selection_ranges);
                });
            }
        });
    }

    pub fn toggle_markdown_task_checkbox(
        &mut self,
        _: &ToggleTaskCheckbox,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.manipulate_mutable_lines_in_markdown(window, cx, |lines| {
            for line in lines.iter_mut() {
                let trimmed_start = line.trim_start_matches([' ', '\t']);
                let indent = &line[..line.len() - trimmed_start.len()];

                let toggled = if let Some(rest) = trimmed_start.strip_prefix("- [ ] ") {
                    format!("{indent}- [x] {rest}")
                } else if let Some(rest) = trimmed_start.strip_prefix("* [ ] ") {
                    format!("{indent}* [x] {rest}")
                } else if let Some(rest) = trimmed_start.strip_prefix("+ [ ] ") {
                    format!("{indent}+ [x] {rest}")
                } else if let Some(rest) = trimmed_start
                    .strip_prefix("- [x] ")
                    .or_else(|| trimmed_start.strip_prefix("- [X] "))
                {
                    format!("{indent}- [ ] {rest}")
                } else if let Some(rest) = trimmed_start
                    .strip_prefix("* [x] ")
                    .or_else(|| trimmed_start.strip_prefix("* [X] "))
                {
                    format!("{indent}* [ ] {rest}")
                } else if let Some(rest) = trimmed_start
                    .strip_prefix("+ [x] ")
                    .or_else(|| trimmed_start.strip_prefix("+ [X] "))
                {
                    format!("{indent}+ [ ] {rest}")
                } else if let Some(rest) = trimmed_start.strip_prefix("- ") {
                    format!("{indent}- [ ] {rest}")
                } else if let Some(rest) = trimmed_start.strip_prefix("* ") {
                    format!("{indent}* [ ] {rest}")
                } else if let Some(rest) = trimmed_start.strip_prefix("+ ") {
                    format!("{indent}+ [ ] {rest}")
                } else {
                    format!("{indent}- [ ] {trimmed_start}")
                };

                *line = Cow::Owned(toggled);
            }
        });
    }

    pub fn increase_markdown_heading_level(
        &mut self,
        _: &IncreaseHeadingLevel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.manipulate_mutable_lines_in_markdown(window, cx, |lines| {
            for line in lines.iter_mut() {
                let trimmed = line.trim_start_matches([' ', '\t']);
                let hashes = trimmed.bytes().take_while(|b| *b == b'#').count();
                let is_heading = hashes > 0
                    && hashes <= 6
                    && trimmed[hashes..].starts_with(' ');
                if is_heading {
                    if hashes < 6 {
                        *line = Cow::Owned(format!("#{trimmed}"));
                    }
                } else {
                    *line = Cow::Owned(format!("# {trimmed}"));
                }
            }
        });
    }

    pub fn decrease_markdown_heading_level(
        &mut self,
        _: &DecreaseHeadingLevel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.manipulate_mutable_lines_in_markdown(window, cx, |lines| {
            for line in lines.iter_mut() {
                let trimmed = line.trim_start_matches([' ', '\t']);
                let hashes = trimmed.bytes().take_while(|b| *b == b'#').count();
                let is_heading = hashes > 0
                    && hashes <= 6
                    && trimmed[hashes..].starts_with(' ');
                if is_heading {
                    if hashes == 1 {
                        *line = Cow::Owned(trimmed[2..].to_string());
                    } else {
                        *line = Cow::Owned(trimmed[1..].to_string());
                    }
                }
            }
        });
    }

    fn toggle_markdown_inline_marker(
        &mut self,
        marker: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_in_markdown_language(cx) || self.read_only(cx) {
            return;
        }

        let marker_len = marker.len();
        self.transact(window, cx, |editor, window, cx| {
            let display_snapshot = editor.display_snapshot(cx);
            let snapshot = editor.buffer.read(cx).snapshot(cx);
            let buffer_len = snapshot.len().0;

            let selections: Vec<_> = editor
                .selections
                .all::<MultiBufferOffset>(&display_snapshot)
                .into_iter()
                .map(|selection| (selection.start.min(selection.end), selection.start.max(selection.end)))
                .collect();

            let mut edits: Vec<(Range<MultiBufferOffset>, String)> = Vec::new();
            let mut new_selection_ranges: Vec<Range<MultiBufferOffset>> = Vec::new();
            let mut delta: isize = 0;

            for (raw_start, raw_end) in selections {
                // If cursor is collapsed, check empty marker pair first, otherwise expand to ASCII word.
                if raw_start == raw_end {
                    let has_before = has_marker_before(&snapshot, raw_start.0, marker);
                    let has_after = has_marker_after(&snapshot, raw_end.0, buffer_len, marker);
                    if has_before && has_after {
                        let del_start = MultiBufferOffset(raw_start.0 - marker_len);
                        let del_end = MultiBufferOffset(raw_end.0 + marker_len);
                        let cursor_pos = (del_start.0 as isize + delta) as usize;
                        delta -= (marker_len * 2) as isize;
                        edits.push((del_start..del_end, String::new()));
                        new_selection_ranges
                            .push(MultiBufferOffset(cursor_pos)..MultiBufferOffset(cursor_pos));
                        continue;
                    }

                    if let Some((word_start, word_end)) =
                        ascii_word_bounds_at(&snapshot, raw_start.0)
                    {
                        let (edit_range, replacement, new_sel) = compute_toggle_edit(
                            &snapshot,
                            word_start,
                            word_end,
                            buffer_len,
                            marker,
                            delta,
                        );
                        delta += replacement.len() as isize
                            - (edit_range.end.0.saturating_sub(edit_range.start.0)) as isize;
                        edits.push((edit_range, replacement));
                        new_selection_ranges.push(new_sel);
                        continue;
                    }

                    let insert_pos = (raw_start.0 as isize + delta) as usize;
                    let replacement = format!("{marker}{marker}");
                    delta += replacement.len() as isize;
                    edits.push((raw_start..raw_end, replacement));
                    let mid = insert_pos + marker_len;
                    new_selection_ranges.push(MultiBufferOffset(mid)..MultiBufferOffset(mid));
                    continue;
                }

                let (edit_range, replacement, new_sel) = compute_toggle_edit(
                    &snapshot,
                    raw_start.0,
                    raw_end.0,
                    buffer_len,
                    marker,
                    delta,
                );
                delta += replacement.len() as isize
                    - (edit_range.end.0.saturating_sub(edit_range.start.0)) as isize;
                edits.push((edit_range, replacement));
                new_selection_ranges.push(new_sel);
            }

            if !edits.is_empty() {
                editor.edit(edits, cx);
                editor.change_selections(SelectionEffects::default(), window, cx, |selections| {
                    selections.select_ranges(new_selection_ranges);
                });
            }
        });
    }

    fn manipulate_mutable_lines_in_markdown<Fn>(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        callback: Fn,
    ) where
        Fn: FnMut(&mut Vec<Cow<'_, str>>),
    {
        if !self.is_in_markdown_language(cx) {
            return;
        }

        self.manipulate_mutable_lines(window, cx, callback);
    }

    fn is_in_markdown_language(&self, cx: &mut App) -> bool {
        let snapshot = self.buffer.read(cx).snapshot(cx);
        let head = self
            .selections
            .newest::<MultiBufferOffset>(&self.display_snapshot(cx))
            .head();
        snapshot
            .language_at(head)
            .is_some_and(|language| language.name() == "Markdown")
    }
}

fn is_markdown_url(text: &str) -> bool {
    !text.is_empty()
        && !text.chars().any(char::is_whitespace)
        && (text.starts_with("http://")
            || text.starts_with("https://")
            || text.starts_with("mailto:")
            || text.starts_with("file://"))
}

fn count_consecutive_stars_before(snapshot: &MultiBufferSnapshot, offset: usize) -> usize {
    let window_start = offset.saturating_sub(4);
    let prefix: String = snapshot
        .text_for_range(MultiBufferOffset(window_start)..MultiBufferOffset(offset))
        .collect();
    prefix.bytes().rev().take_while(|b| *b == b'*').count()
}

fn count_consecutive_stars_after(
    snapshot: &MultiBufferSnapshot,
    offset: usize,
    buffer_len: usize,
) -> usize {
    let window_end = (offset + 4).min(buffer_len);
    let suffix: String = snapshot
        .text_for_range(MultiBufferOffset(offset)..MultiBufferOffset(window_end))
        .collect();
    suffix.bytes().take_while(|b| *b == b'*').count()
}

fn has_marker_before(snapshot: &MultiBufferSnapshot, offset: usize, marker: &str) -> bool {
    if offset < marker.len() {
        return false;
    }
    if marker == "*" {
        return count_consecutive_stars_before(snapshot, offset) % 2 == 1;
    }
    let slice: String = snapshot
        .text_for_range(MultiBufferOffset(offset - marker.len())..MultiBufferOffset(offset))
        .collect();
    slice == marker
}

fn has_marker_after(
    snapshot: &MultiBufferSnapshot,
    offset: usize,
    buffer_len: usize,
    marker: &str,
) -> bool {
    if offset + marker.len() > buffer_len {
        return false;
    }
    if marker == "*" {
        return count_consecutive_stars_after(snapshot, offset, buffer_len) % 2 == 1;
    }
    let slice: String = snapshot
        .text_for_range(MultiBufferOffset(offset)..MultiBufferOffset(offset + marker.len()))
        .collect();
    slice == marker
}

fn ascii_word_bounds_at(snapshot: &MultiBufferSnapshot, offset: usize) -> Option<(usize, usize)> {
    let point = snapshot.offset_to_point(MultiBufferOffset(offset));
    let line_start = snapshot.point_to_offset(Point::new(point.row, 0)).0;
    let line_end = snapshot
        .point_to_offset(Point::new(point.row, snapshot.line_len(MultiBufferRow(point.row))))
        .0;
    let line_text: String = snapshot
        .text_for_range(MultiBufferOffset(line_start)..MultiBufferOffset(line_end))
        .collect();
    let rel = offset.saturating_sub(line_start).min(line_text.len());
    if !line_text.is_char_boundary(rel) {
        return None;
    }

    let is_word_byte = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let bytes = line_text.as_bytes();
    let mut start = rel;
    while start > 0 && is_word_byte(bytes[start - 1]) {
        start -= 1;
    }
    let mut end = rel;
    while end < bytes.len() && is_word_byte(bytes[end]) {
        end += 1;
    }

    (start < end).then_some((line_start + start, line_start + end))
}

fn compute_toggle_edit(
    snapshot: &MultiBufferSnapshot,
    start: usize,
    end: usize,
    buffer_len: usize,
    marker: &str,
    delta: isize,
) -> (Range<MultiBufferOffset>, String, Range<MultiBufferOffset>) {
    let marker_len = marker.len();
    let selected_text: String = snapshot
        .text_for_range(MultiBufferOffset(start)..MultiBufferOffset(end))
        .collect();

    // Case 1: The selection itself includes the opening and closing markers.
    let self_wrapped = if marker == "*" {
        let lead = selected_text.bytes().take_while(|b| *b == b'*').count();
        let trail = selected_text.bytes().rev().take_while(|b| *b == b'*').count();
        selected_text.len() > 2 && lead % 2 == 1 && trail % 2 == 1
    } else {
        selected_text.len() >= marker_len * 2
            && selected_text.starts_with(marker)
            && selected_text.ends_with(marker)
    };

    if self_wrapped {
        let inner = selected_text[marker_len..selected_text.len() - marker_len].to_string();
        let new_start = (start as isize + delta) as usize;
        let new_end = new_start + inner.len();
        return (
            MultiBufferOffset(start)..MultiBufferOffset(end),
            inner,
            MultiBufferOffset(new_start)..MultiBufferOffset(new_end),
        );
    }

    // Case 2: Markers sit immediately outside the selection -> unwrap them.
    if has_marker_before(snapshot, start, marker)
        && has_marker_after(snapshot, end, buffer_len, marker)
    {
        let outer_start = start - marker_len;
        let outer_end = end + marker_len;
        let new_start = (outer_start as isize + delta) as usize;
        let new_end = new_start + selected_text.len();
        return (
            MultiBufferOffset(outer_start)..MultiBufferOffset(outer_end),
            selected_text,
            MultiBufferOffset(new_start)..MultiBufferOffset(new_end),
        );
    }

    // Case 3: Wrap selection with marker and keep selection on the inner text.
    let wrapped = format!("{marker}{selected_text}{marker}");
    let new_start = (start as isize + delta) as usize + marker_len;
    let new_end = new_start + selected_text.len();
    (
        MultiBufferOffset(start)..MultiBufferOffset(end),
        wrapped,
        MultiBufferOffset(new_start)..MultiBufferOffset(new_end),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor_tests::init_test;
    use crate::test::editor_test_context::EditorTestContext;
    use language::{Language, LanguageConfig};

    fn markdown_language() -> Arc<Language> {
        Arc::new(Language::new(
            LanguageConfig {
                name: "Markdown".into(),
                ..Default::default()
            },
            None,
        ))
    }

    async fn new_markdown_editor(text: &str, cx: &mut gpui::TestAppContext) -> EditorTestContext {
        init_test(cx, |_| {});
        let mut editor_cx = EditorTestContext::new(cx).await;
        editor_cx.update_buffer(|buffer, cx| {
            buffer.set_language(Some(markdown_language()), cx);
        });
        editor_cx.set_state(text);
        editor_cx
    }

    #[gpui::test]
    async fn test_markdown_bold_italic_strike_code_toggles(cx: &mut gpui::TestAppContext) {
        let mut editor_cx = new_markdown_editor("hello «worldˇ» end", cx).await;

        editor_cx.update_editor(|editor, window, cx| {
            editor.toggle_markdown_bold(&ToggleBold, window, cx);
        });
        editor_cx.assert_editor_state("hello **«worldˇ»** end");

        // Toggling italic inside bold wraps cleanly without colliding with `**`.
        editor_cx.update_editor(|editor, window, cx| {
            editor.toggle_markdown_italic(&ToggleItalic, window, cx);
        });
        editor_cx.assert_editor_state("hello ***«worldˇ»*** end");

        // Toggling italic again unwraps only the single `*`, leaving `**world**`.
        editor_cx.update_editor(|editor, window, cx| {
            editor.toggle_markdown_italic(&ToggleItalic, window, cx);
        });
        editor_cx.assert_editor_state("hello **«worldˇ»** end");

        // Toggling bold again unwraps `**`.
        editor_cx.update_editor(|editor, window, cx| {
            editor.toggle_markdown_bold(&ToggleBold, window, cx);
        });
        editor_cx.assert_editor_state("hello «worldˇ» end");

        // Strikethrough + inline code round-trip.
        editor_cx.update_editor(|editor, window, cx| {
            editor.toggle_markdown_strikethrough(&ToggleStrikethrough, window, cx);
        });
        editor_cx.assert_editor_state("hello ~~«worldˇ»~~ end");

        editor_cx.update_editor(|editor, window, cx| {
            editor.toggle_markdown_strikethrough(&ToggleStrikethrough, window, cx);
            editor.toggle_markdown_inline_code(&ToggleInlineCode, window, cx);
        });
        editor_cx.assert_editor_state("hello `«worldˇ»` end");
    }

    #[gpui::test]
    async fn test_markdown_insert_link_and_checkbox_and_headings(cx: &mut gpui::TestAppContext) {
        let mut editor_cx = new_markdown_editor("visit «Zedˇ»", cx).await;
        editor_cx.update(|_window, cx| {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                "https://zed.dev".to_string(),
            ));
        });
        editor_cx.update_editor(|editor, window, cx| {
            editor.insert_markdown_link(&InsertLink, window, cx);
        });
        editor_cx.assert_editor_state("visit [Zed](https://zed.dev)ˇ");

        // Task checkbox cycle: plain -> `- [ ] ` -> `- [x] ` -> `- [ ] `.
        editor_cx.set_state("  buy milkˇ");
        editor_cx.update_editor(|editor, window, cx| {
            editor.toggle_markdown_task_checkbox(&ToggleTaskCheckbox, window, cx);
        });
        assert_eq!(editor_cx.buffer_text(), "  - [ ] buy milk");

        editor_cx.update_editor(|editor, window, cx| {
            editor.toggle_markdown_task_checkbox(&ToggleTaskCheckbox, window, cx);
        });
        assert_eq!(editor_cx.buffer_text(), "  - [x] buy milk");

        // Heading increase / decrease.
        editor_cx.set_state("Section Titleˇ");
        editor_cx.update_editor(|editor, window, cx| {
            editor.increase_markdown_heading_level(&IncreaseHeadingLevel, window, cx);
            editor.increase_markdown_heading_level(&IncreaseHeadingLevel, window, cx);
        });
        assert_eq!(editor_cx.buffer_text(), "## Section Title");

        editor_cx.update_editor(|editor, window, cx| {
            editor.decrease_markdown_heading_level(&DecreaseHeadingLevel, window, cx);
            editor.decrease_markdown_heading_level(&DecreaseHeadingLevel, window, cx);
        });
        assert_eq!(editor_cx.buffer_text(), "Section Title");
    }

    #[gpui::test]
    async fn test_markdown_blockquote_enter_continuation_and_exit(cx: &mut gpui::TestAppContext) {
        let mut editor_cx = new_markdown_editor("> first lineˇ", cx).await;
        editor_cx.update_editor(|editor, window, cx| {
            editor.newline(&Newline, window, cx);
        });
        editor_cx.assert_editor_state("> first line\n> ˇ");

        // Pressing Enter again on the empty `> ` line exits the blockquote cleanly.
        editor_cx.update_editor(|editor, window, cx| {
            editor.newline(&Newline, window, cx);
        });
        editor_cx.assert_editor_state("> first line\nˇ");
    }
}
