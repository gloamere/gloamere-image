//! Opt-in probe bridge. Input is injected before egui processes a frame.
use super::*;
use gloamere_ui_probe::{
    Command,
    pipe::{Request, Server},
};

#[derive(Clone)]
pub(crate) struct Widget {
    id: String,
    label: String,
    rect: Rect,
    enabled: bool,
    menu: Option<Vec<usize>>,
}
#[derive(Clone, Default)]
struct Snapshot {
    frame: u64,
    widgets: Vec<Widget>,
    menu_prefix: Vec<usize>,
    menu_next: usize,
}
fn snapshot_id() -> egui::Id {
    egui::Id::new("ui-probe-snapshot")
}

pub(crate) fn record(
    ctx: &egui::Context,
    id: String,
    label: &str,
    response: &egui::Response,
    menu: bool,
    enabled: bool,
) {
    if !ctx.data(|data| {
        data.get_temp::<bool>(egui::Id::new("ui-probe-enabled"))
            .unwrap_or(false)
    }) {
        return;
    }
    let frame = ctx.cumulative_frame_nr();
    let viewport = ctx.viewport_rect();
    ctx.data_mut(|data| {
        let snapshot = data.get_temp_mut_or_default::<Snapshot>(snapshot_id());
        if snapshot.frame != frame {
            *snapshot = Snapshot {
                frame,
                ..Default::default()
            };
        }
        let path = menu.then(|| {
            let mut path = snapshot.menu_prefix.clone();
            path.push(snapshot.menu_next);
            snapshot.menu_next += 1;
            path
        });
        if snapshot.widgets.len() < 512 && viewport.intersects(response.rect) {
            snapshot.widgets.push(Widget {
                id,
                label: label.into(),
                rect: response.rect,
                enabled: response.enabled() && enabled,
                menu: path,
            });
        }
    });
}

pub(crate) fn menu_group<R>(
    ui: &mut egui::Ui,
    label: &str,
    body: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::CollapsingResponse<R> {
    let ctx = ui.ctx().clone();
    let (prefix, next) = ctx.data_mut(|data| {
        let snapshot = data.get_temp_mut_or_default::<Snapshot>(snapshot_id());
        let mut child = snapshot.menu_prefix.clone();
        child.push(snapshot.menu_next);
        let saved = (snapshot.menu_prefix.clone(), snapshot.menu_next);
        snapshot.menu_prefix = child;
        snapshot.menu_next = 0;
        saved
    });
    let result = ui.collapsing(label, body);
    ctx.data_mut(|data| {
        let snapshot = data.get_temp_mut_or_default::<Snapshot>(snapshot_id());
        snapshot.menu_prefix = prefix;
        snapshot.menu_next = next;
    });
    record(
        &ctx,
        format!("widget-{:x}", result.header_response.id.value()),
        label,
        &result.header_response,
        true,
        true,
    );
    result
}

pub(super) struct Probe {
    server: Server,
    pending: Option<(mpsc::SyncSender<String>, Option<PathBuf>, Instant)>,
    quitting: bool,
    pub(super) capture_next_frame: bool,
}

fn error(message: impl ToString) -> String {
    serde_json::json!({"error": message.to_string()}).to_string()
}

impl ImageApp {
    pub(crate) fn enable_probe(&mut self, ctx: &egui::Context) -> std::io::Result<()> {
        let repaint = ctx.clone();
        let server = Server::start(gloamere_ui_probe::pipe::NAME, move || {
            repaint.request_repaint()
        })?;
        ctx.data_mut(|data| data.insert_temp(egui::Id::new("ui-probe-enabled"), true));
        self.probe = Some(Probe {
            server,
            pending: None,
            quitting: false,
            capture_next_frame: false,
        });
        Ok(())
    }

    fn probe_widgets(&self, ctx: &egui::Context) -> Vec<Widget> {
        let mut widgets = ctx
            .data(|data| data.get_temp::<Snapshot>(snapshot_id()))
            .unwrap_or_default()
            .widgets;
        if let Some(rect) = self.canvas_viewport {
            widgets.push(Widget {
                id: "viewer".into(),
                label: "图片画布".into(),
                rect,
                enabled: self.pixels.is_some(),
                menu: None,
            });
        }
        widgets
    }

    pub(super) fn probe_raw_input(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        let Some(mut probe) = self.probe.take() else {
            return;
        };
        if probe.quitting {
            if probe.server.quit_reply_drained() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(10));
            }
            self.probe = Some(probe);
            return;
        }
        if let Some((reply, path, started)) = probe.pending.take() {
            if let Some(path) = path {
                let screenshot = input.events.iter().find_map(|event| match event {
                    egui::Event::Screenshot {
                        viewport_id, image, ..
                    } if *viewport_id == egui::ViewportId::ROOT => Some(image),
                    _ => None,
                });
                if let Some(image) = screenshot {
                    let bytes: Vec<_> = image
                        .pixels
                        .iter()
                        .flat_map(|pixel| pixel.to_array())
                        .collect();
                    let result = image::save_buffer(
                        &path,
                        &bytes,
                        image.size[0] as u32,
                        image.size[1] as u32,
                        image::ColorType::Rgba8,
                    );
                    let _ = reply.send(match result {
                        Ok(()) => "{\"ok\":true}".into(),
                        Err(error) => self::error(error),
                    });
                } else if started.elapsed().as_secs() >= 4 {
                    let _ = reply.send(error("截图超时，请确保窗口可见"));
                } else {
                    probe.pending = Some((reply, Some(path), started));
                    ctx.request_repaint_after(std::time::Duration::from_millis(20));
                }
            } else {
                input
                    .events
                    .push(egui::Event::ModifiersChanged(egui::Modifiers::NONE));
                let _ = reply.send("{\"ok\":true}".into());
            }
        }
        if probe.pending.is_none()
            && let Some(Request { command, reply }) = probe.server.try_recv()
        {
            let result = match command {
                Err(error) => Some(self::error(error)),
                Ok(Command::State(id)) if id == "viewer" => {
                    let [width, height] = if self.pixels.is_some() { self.dimensions() } else { [0, 0] };
                    let pyramid = light_image_tool::pyramid::Pyramid::new(width, height);
                    Some(serde_json::json!({
                        "levels":pyramid.levels().iter().map(|level| serde_json::json!({
                            "index":level.index,"width":level.width,"height":level.height
                        })).collect::<Vec<_>>(),
                        "tile_size":light_image_tool::pyramid::DEFAULT_TILE_EDGE,
                        "zoom":self.zoom,"pan":[self.pan.x,self.pan.y],"level":self.display_level,
                        "image":[width,height],"loading":self.loading,"busy":self.work.is_some(),
                        "generation":self.generation,"folder_count":self.siblings.len(),
                        "reader":self.reader.diagnostics(),
                        "picture":self.canvas_image_rect.map(|r|[r.min.x,r.min.y,r.max.x,r.max.y]),
                        "manual_pause":self.playback.as_ref().map(|p|p.manual_paused),
                        "position":self.position,"slideshow":self.browse.running,
                        "page":self.pdf_page().map(|doc|doc.page),
                        "editing":self.editing,"annotating":self.marks.enabled,
                        "compare":self.comparison.active(),"dirty":self.unsaved(),
                        "info":self.info_open,"batch":self.batch.is_some(),
                        "settings":self.settings_page.is_some(),"ui_percent":self.browse.options.ui_percent,
                        "export":self.export_dialog,"has_error":self.error.is_some()
                    }).to_string())
                }
                Ok(Command::State(_)) => Some(error("状态目标不存在")),
                Ok(Command::Tree) => Some(serde_json::json!({"widgets": self.probe_widgets(ctx).iter().map(widget_json).collect::<Vec<_>>()}).to_string()),
                Ok(Command::Widget(id)) => Some(self.probe_widgets(ctx).iter().find(|widget| widget.id == id).map_or_else(|| error("控件不存在"), |widget| widget_json(widget).to_string())),
                Ok(Command::Screenshot(path)) => {
                    // The native GPU may be idle. Submit inside the next viewport pass,
                    // where the renderer and its one-shot readback wakeup are available.
                    probe.capture_next_frame = true;
                    ctx.request_repaint();
                    probe.pending = Some((reply.clone(), Some(path.into()), Instant::now()));
                    None
                }
                Ok(Command::Quit) => {
                    probe.quitting = true;
                    ctx.request_repaint_after(std::time::Duration::from_millis(10));
                    Some("{\"ok\":true}".into())
                }
                Ok(command) => {
                    let widgets = self.probe_widgets(ctx);
                    let position = widgets.iter().find(|widget| widget.enabled && match &command {
                        Command::Click(id) | Command::Wheel { id, .. } => widget.id == *id,
                        Command::MenuPath(path) => widget.menu.as_ref() == Some(path),
                        _ => false,
                    }).map(|widget| widget.rect.center());
                    match gloamere_ui_probe::input::events(&command, position) {
                        Ok(events) => {
                            input.events.extend(events);
                            input.focused = true;
                            probe.pending = Some((reply.clone(), None, Instant::now()));
                            ctx.request_repaint();
                            None
                        }
                        Err(error) => Some(self::error(error)),
                    }
                }
            };
            if let Some(result) = result {
                let _ = reply.send(result);
            }
        }
        self.probe = Some(probe);
    }
}

fn widget_json(widget: &Widget) -> serde_json::Value {
    serde_json::json!({"id":widget.id,"label":widget.label,"rect":[widget.rect.min.x,widget.rect.min.y,widget.rect.max.x,widget.rect.max.y],"enabled":widget.enabled,"menu":widget.menu})
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};

    #[test]
    fn quit_delivers_its_json_reply_before_the_viewer_closes() {
        let ctx = egui::Context::default();
        let mut app = ImageApp::from_context(ctx.clone(), "quit-probe-test".into(), None, None);
        let name = format!(
            "{}-quit-test-{}",
            gloamere_ui_probe::pipe::NAME,
            std::process::id()
        );
        app.probe = Some(Probe {
            server: Server::start(&name, || {}).unwrap(),
            pending: None,
            quitting: false,
            capture_next_frame: false,
        });
        let client = std::thread::spawn(move || {
            let mut stream = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(name)
                .unwrap();
            stream.write_all(b"quit\n").unwrap();
            // A queued response must survive until a slow client actually reads it.
            std::thread::sleep(std::time::Duration::from_millis(150));
            let mut reply = String::new();
            BufReader::new(stream).read_line(&mut reply).unwrap();
            reply
        });
        let deadline = Instant::now() + std::time::Duration::from_secs(3);
        loop {
            let mut input = egui::RawInput::default();
            app.probe_raw_input(&ctx, &mut input);
            let mut output = ctx.run_ui(input, |_| {});
            output.textures_delta.clear();
            if output.viewport_output.values().any(|viewport| {
                viewport
                    .commands
                    .iter()
                    .any(|command| matches!(command, egui::ViewportCommand::Close))
            }) {
                break;
            }
            assert!(Instant::now() < deadline, "quit did not close the viewport");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        drop(app);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&client.join().unwrap()).unwrap(),
            serde_json::json!({"ok":true})
        );
    }

    #[test]
    fn pipe_drives_viewer_zoom_and_reports_actual_state() {
        let ctx = egui::Context::default();
        let mut app = ImageApp::from_context(ctx.clone(), "probe-test".into(), None, None);
        app.pixels = Some(Arc::new(
            light_image_tool::memory::Pixels::from_image(image::RgbaImage::new(1024, 512)).unwrap(),
        ));
        app.fit = false;
        let name = format!(
            "{}-viewer-test-{}",
            gloamere_ui_probe::pipe::NAME,
            std::process::id()
        );
        let server = Server::start(&name, || {}).unwrap();
        app.probe = Some(Probe {
            server,
            pending: None,
            quitting: false,
            capture_next_frame: false,
        });
        ctx.data_mut(|data| data.insert_temp(egui::Id::new("ui-probe-enabled"), true));
        let (done, results) = mpsc::channel();
        let client = std::thread::spawn(move || {
            let stream = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(name)
                .unwrap();
            let mut writer = stream.try_clone().unwrap();
            let mut reader = BufReader::new(stream);
            let mut responses = Vec::new();
            for line in [
                "state viewer",
                "click zoom_in",
                "state viewer",
                "tree",
                "key ctrl+shift+s",
                "invalid",
            ] {
                writeln!(writer, "{line}").unwrap();
                let mut response = String::new();
                reader.read_line(&mut response).unwrap();
                responses.push(serde_json::from_str::<serde_json::Value>(&response).unwrap());
            }
            done.send(responses).unwrap();
        });
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        let responses = loop {
            let mut input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1180.0, 780.0))),
                focused: true,
                ..Default::default()
            };
            app.probe_raw_input(&ctx, &mut input);
            let mut output = ctx.run_ui(input, |ui| app.toolbar(ui));
            output.textures_delta.clear();
            if let Ok(responses) = results.try_recv() {
                break responses;
            }
            assert!(Instant::now() < deadline, "viewer probe did not finish");
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        client.join().unwrap();
        assert_eq!(responses[0]["zoom"], 1.0);
        assert_eq!(responses[0]["levels"][0]["width"], 1024);
        assert_eq!(responses[0]["tile_size"], 2048);
        assert_eq!(responses[2]["zoom"], 1.25);
        assert_eq!(responses[2]["pan"], serde_json::json!([0.0, 0.0]));
        assert_eq!(responses[2]["level"], 0);
        assert!(
            responses[3]["widgets"]
                .as_array()
                .unwrap()
                .iter()
                .any(|widget| widget["id"] == "zoom_in")
        );
        assert!(responses[5]["error"].is_string());
    }
}
