#![cfg(windows)]

use std::path::PathBuf;
use std::process::Command;

#[test]
fn sdk_com_sequence_returns_a_real_thumbnail() {
    let directory = tempfile::tempdir().expect("create COM staging directory");
    let target = std::env::current_exe().unwrap();
    let deps = target.parent().unwrap();
    let profile = deps.parent().unwrap();
    let dll = [
        deps.join("gloamere_shell.dll"),
        profile.join("gloamere_shell.dll"),
    ]
    .into_iter()
    .find(|path| path.is_file())
    .expect("cargo must build the shell cdylib");
    let app = std::env::var_os("GLOAMERE_THUMBNAIL_APP")
        .map(PathBuf::from)
        .unwrap_or_else(|| profile.join("gloamere-image.exe"));
    assert!(
        app.is_file(),
        "build gloamere-image first or set GLOAMERE_THUMBNAIL_APP: {}",
        app.display()
    );
    std::fs::copy(dll, directory.path().join("gloamere_shell.dll")).unwrap();
    std::fs::copy(app, directory.path().join("gloamere-image.exe")).unwrap();

    // A hand-built opaque BMP avoids sharing the production encoder's assumptions.
    let mut bmp = vec![0u8; 54 + 128 * 96 * 4];
    bmp[..2].copy_from_slice(b"BM");
    let length = bmp.len() as u32;
    bmp[2..6].copy_from_slice(&length.to_le_bytes());
    for (offset, value) in [(10, 54u32), (14, 40), (18, 128), (22, 96)] {
        bmp[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    bmp[26..28].copy_from_slice(&1u16.to_le_bytes());
    bmp[28..30].copy_from_slice(&32u16.to_le_bytes());
    for pixel in bmp[54..].as_chunks_mut::<4>().0 {
        pixel.copy_from_slice(&[19, 45, 201, 255]);
    }
    std::fs::write(directory.path().join("sample.bmp"), bmp).unwrap();
    std::fs::write(directory.path().join("invalid.bmp"), b"invalid image data").unwrap();

    let source = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/thumbnail_probe.cpp");
    let compile = Command::new("cl.exe")
        .current_dir(directory.path())
        .args(["/nologo", "/EHsc", "/W4", "/WX"])
        .arg(source)
        .args([
            "/Fe:thumbnail_probe.exe",
            "ole32.lib",
            "gdi32.lib",
            "propsys.lib",
        ])
        .output()
        .expect("run cl.exe from the vcvars64.bat environment");
    assert!(
        compile.status.success(),
        "native probe compilation failed:\n{}\n{}",
        String::from_utf8_lossy(&compile.stdout),
        String::from_utf8_lossy(&compile.stderr)
    );
    let output = Command::new(directory.path().join("thumbnail_probe.exe"))
        .current_dir(directory.path())
        .output()
        .expect("run isolated SDK COM probe");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "COM probe failed ({:?}):\n{stdout}\n{}",
        output.status.code(),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        stdout.contains("ok bitmap=96x72 bpp=32 alpha=2"),
        "{stdout}"
    );
    println!("{stdout}");

    // Ordinary upgrades keep a frozen launcher. In the installed layout even a
    // launcher without thumbnail support must resolve to the current UI worker.
    let ui = profile.join("gloamere-image-ui.exe");
    if ui.is_file() {
        // Windows can still hold the first worker image open after the probe exits.
        // Stage the installed layout separately so it never rewrites that image.
        let installed = directory.path().join("installed");
        let runtime = installed.join("runtime");
        std::fs::create_dir_all(&runtime).unwrap();
        for name in [
            "thumbnail_probe.exe",
            "gloamere_shell.dll",
            "sample.bmp",
            "invalid.bmp",
        ] {
            std::fs::copy(directory.path().join(name), installed.join(name)).unwrap();
        }
        std::fs::copy(ui, runtime.join("gloamere-image-ui.exe")).unwrap();
        std::fs::write(installed.join("gloamere-image.exe"), b"older launcher").unwrap();
        let output = Command::new(installed.join("thumbnail_probe.exe"))
            .current_dir(&installed)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("ok bitmap=96x72 bpp=32 alpha=2"),
            "installed COM probe failed ({:?}):\n{stdout}\n{}",
            output.status.code(),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
