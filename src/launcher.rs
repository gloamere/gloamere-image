#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    // The Explorer thumbnail handler runs this binary per file; it must never open a
    // window, never touch the updater lock, and always exit with a status code.
    match light_image_tool::cli::thumbnail_request(&args) {
        Ok(Some(request)) => std::process::exit(render_thumbnail(request)),
        Ok(None) => {}
        Err(error) => {
            log::error!("{error}");
            std::process::exit(2);
        }
    }
    let silent = args
        .first()
        .is_some_and(|a| a == "--installer-transaction" || a == "--update-helper");
    match light_image_tool::updater::launch::run(args) {
        Ok(code) => std::process::exit(code),
        Err(error) => {
            log::error!("{error}");
            if !silent {
                rfd::MessageDialog::new()
                    .set_title("gloamere-image · 启动与恢复")
                    .set_description(error.to_string())
                    .set_level(rfd::MessageLevel::Error)
                    .show();
            }
            std::process::exit(1);
        }
    }
}

/// Render one thumbnail and write it beside the caller's output path.
///
/// Distinct exit codes let the shell handler (and our own tests) tell "cannot decode"
/// apart from "cannot write", which is the difference between a broken decoder and a
/// full or read-only cache directory.
fn render_thumbnail(request: light_image_tool::cli::ThumbnailRequest) -> i32 {
    let cancel = light_image_tool::Cancellation::default();
    let image = match light_image_tool::pipeline::thumbnail(&request.path, request.edge, &cancel) {
        Ok(image) => image,
        Err(error) => {
            log::warn!("缩略图生成失败 {}：{error}", request.path.display());
            return 3;
        }
    };
    match light_image_tool::thumbnail::write_bmp(&request.output, &image) {
        Ok(()) => 0,
        Err(error) => {
            log::warn!("缩略图写入失败 {}：{error}", request.output.display());
            4
        }
    }
}
