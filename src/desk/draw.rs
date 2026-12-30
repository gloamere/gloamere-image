use super::*;
impl Desk {
    pub(super) fn draw_ui(&mut self, ui: &mut Ui) {
        let Some(image) = self.source.clone() else {
            note(ui, "打开图片后可在此添加标注。");
            return;
        };
        let start = ui.cursor().top();
        self.board.tool_row(ui);
        self.board.options(ui);
        let height = (self.height - (ui.cursor().top() - start) - 52.).max(156.);
        let (map, response) = picture(ui, &self.tiles, &image, height, true);
        self.board.input(
            ui,
            &response,
            map,
            ui.is_enabled(),
            &image,
            Zone::new(0, 0, image.width(), image.height()),
        );
        ui.horizontal_wrapped(|ui| {
            if minor(ui, "撤销") {
                self.board.undo(false);
            }
            if minor(ui, "重做") {
                self.board.undo(true);
            }
            if primary(
                ui,
                "预览合成",
                !self.board.empty() && !self.board.active_drag(),
            ) {
                match self.board.commands(ui.ctx()) {
                    Ok(marks) => self.start(ui, "合成图层", move |t| {
                        markup::flatten(&image, &marks, t).map(|p| Output::Image("标注副本", p))
                    }),
                    Err(e) => self.fail(e),
                }
            }
        });
    }
}
