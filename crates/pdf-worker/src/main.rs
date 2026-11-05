fn main() {
    #[cfg(windows)]
    if let Err(error) = run() {
        eprintln!("PDF 页面渲染失败：{error}");
        std::process::exit(2);
    }
    #[cfg(not(windows))]
    std::process::exit(2);
}

#[cfg(windows)]
fn run() -> Result<(), Box<dyn std::error::Error>> {
    use gloamere_pdf_worker::{Job, raster};
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let [input, page, edge, output] = args.as_slice() else {
        return Err("参数：<PDF 路径> <页码> <最长边> <输出路径>".into());
    };
    let page = page.to_str().ok_or("页码无效")?.parse()?;
    let edge = edge.to_str().ok_or("最长边无效")?.parse()?;
    let image = raster::render(std::path::Path::new(input), Job::new(page, edge)?)?;
    raster::write_output(std::path::Path::new(output), &image)?;
    Ok(())
}
