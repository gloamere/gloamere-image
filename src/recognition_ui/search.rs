use super::*;

#[derive(Default)]
pub(super) struct Find {
    pub(super) open: bool,
    pub(super) matches: Vec<Range<usize>>,
    query: String,
    index: usize,
    focus: bool,
}

// OCR geometry and egui cursors count Unicode scalars, not UTF-8 bytes.
fn ranges(text: &str, query: &str) -> Vec<Range<usize>> {
    if query.is_empty() {
        return vec![];
    }
    let text = text.to_ascii_lowercase();
    let query = query.to_ascii_lowercase();
    let mut byte = 0;
    let mut at = 0;
    let len = query.chars().count();
    text.match_indices(&query)
        .map(|(start, _)| {
            at += text[byte..start].chars().count();
            byte = start;
            at..at + len
        })
        .collect()
}

impl Reader {
    pub(super) fn search_for(&mut self, query: String) {
        self.find.query = query;
        self.open_find();
        self.refresh_matches();
    }
    pub(in crate::app) fn open_find(&mut self) {
        if !self.active() || self.region {
            return;
        }
        self.direct = false;
        self.switch_tab(Mode::Text);
        self.collapsed = false;
        self.find.open = true;
        self.find.focus = true;
    }

    pub(super) fn refresh_matches(&mut self) {
        self.find.index = 0;
        self.find.matches = ranges(&self.edited, &self.find.query);
        if self.find.open {
            self.selection = self.find.matches.first().cloned();
            self.sync_cursor = true;
            self.floating = false;
        }
    }

    pub(super) fn search_field(&mut self, ui: &mut egui::Ui) {
        let p = app_theme::palette(ui.ctx());
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 3.;
            let w = ui.available_width();
            let r = ui.add(
                egui::TextEdit::singleline(&mut self.find.query)
                    .char_limit(256)
                    .desired_width((w - 151.).max(42.))
                    .hint_text("查找文字"),
            );
            if std::mem::take(&mut self.find.focus) {
                r.request_focus();
            }
            if r.changed() {
                self.refresh_matches();
            }
            let n = self.find.matches.len();
            let count = if n == 0 {
                "0".into()
            } else {
                format!("{}/{n}", self.find.index + 1)
            };
            ui.add_sized(
                [44., 26.],
                egui::Label::new(egui::RichText::new(&count).size(12.).color(p.muted)).truncate(),
            )
            .on_hover_text(count);
            let enter =
                (r.has_focus() || r.lost_focus()) && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let back = button(ui, "prev_hit", "", Some(Icon::Previous), Style::Quiet, 26.)
                .on_hover_text("上一处 · Shift+Enter")
                .clicked()
                || enter && ui.input(|i| i.modifiers.shift);
            let next = button(ui, "next_hit", "", Some(Icon::Next), Style::Quiet, 26.)
                .on_hover_text("下一处 · Enter")
                .clicked();
            if back || next || enter {
                if n > 0 {
                    self.find.index = (self.find.index + if back { n - 1 } else { 1 }) % n;
                    self.pick(self.find.matches[self.find.index].clone(), false);
                }
                r.request_focus();
            }
            if button(ui, "close_find", "", Some(Icon::Close), Style::Quiet, 26.)
                .on_hover_text("关闭查找 · Esc")
                .clicked()
            {
                self.escape();
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn matches_use_character_offsets_for_mixed_content() {
        assert_eq!(ranges("甲aB⓪ 乙AB", "Ab"), vec![1..3, 6..8]);
        assert_eq!(ranges("新乡，新乡😀新乡", "新乡"), vec![0..2, 3..5, 6..8]);
        assert!(ranges("图", "").is_empty());
    }
}
