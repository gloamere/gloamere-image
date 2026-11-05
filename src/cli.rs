//! Explorer paths are OsStrings and are never interpreted by a command shell.
use crate::{Result, ToolError};
use std::{ffi::OsString, path::PathBuf};

/// Smallest and largest thumbnail edge the headless mode will render.
pub const MIN_THUMB_EDGE: u32 = 16;
pub const MAX_THUMB_EDGE: u32 = 4096;

/// `--thumbnail <path> <edge> <out>`: one image, one size, one file, then exit.
///
/// This is the contract the Explorer thumbnail handler calls. The handler passes an
/// argument vector, so a path containing spaces or quotes is never re-parsed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThumbnailRequest {
    pub path: PathBuf,
    pub edge: u32,
    pub output: PathBuf,
}

/// Parse the headless thumbnail mode; `Ok(None)` when the flag is absent, so the
/// normal launch path is untouched.
pub fn thumbnail_request(args: &[OsString]) -> Result<Option<ThumbnailRequest>> {
    if args.first().is_none_or(|flag| flag != "--thumbnail") {
        return Ok(None);
    }
    let [_, path, edge, output] = args else {
        return Err(ToolError::Invalid(
            "请使用：--thumbnail \"图片路径\" <边长 16-4096> \"输出 BMP 路径\"".into(),
        ));
    };
    if path.is_empty() || output.is_empty() {
        return Err(ToolError::Invalid("缩略图路径不能为空".into()));
    }
    let edge = edge
        .to_str()
        .and_then(|value| value.parse::<u32>().ok())
        .filter(|edge| (MIN_THUMB_EDGE..=MAX_THUMB_EDGE).contains(edge))
        .ok_or_else(|| {
            ToolError::Invalid(format!(
                "缩略图边长必须是 {MIN_THUMB_EDGE}-{MAX_THUMB_EDGE} 之间的整数"
            ))
        })?;
    Ok(Some(ThumbnailRequest {
        path: path.into(),
        edge,
        output: output.into(),
    }))
}

pub fn open_path(args: &[OsString]) -> Result<Option<PathBuf>> {
    match args {
        [] => Ok(None),
        [flag, path] if flag == "--open" && !path.is_empty() => Ok(Some(path.into())),
        [path] if !path.is_empty() && !path.to_string_lossy().starts_with("--") => {
            Ok(Some(path.into()))
        }
        _ => Err(ToolError::Invalid(
            "请使用：gloamere-image.exe --open \"图片路径\"，或传入单张图片路径".into(),
        )),
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }

    #[test]
    fn thumbnail_mode_takes_exactly_three_positional_arguments() {
        let request = thumbnail_request(&args(&["--thumbnail", "a.png", "96", "out.bmp"]))
            .expect("parse")
            .expect("present");
        assert_eq!(request.path, PathBuf::from("a.png"));
        assert_eq!(request.edge, 96);
        assert_eq!(request.output, PathBuf::from("out.bmp"));
    }

    #[test]
    fn thumbnail_mode_rejects_bad_arity_and_bad_edge() {
        assert!(thumbnail_request(&args(&["--thumbnail", "a.png", "96"])).is_err());
        assert!(thumbnail_request(&args(&["--thumbnail", "a.png", "96", "o.bmp", "x"])).is_err());
        assert!(thumbnail_request(&args(&["--thumbnail", "a.png", "8", "o.bmp"])).is_err());
        assert!(thumbnail_request(&args(&["--thumbnail", "a.png", "99999", "o.bmp"])).is_err());
        assert!(thumbnail_request(&args(&["--thumbnail", "a.png", "abc", "o.bmp"])).is_err());
        assert!(thumbnail_request(&args(&["--thumbnail", "", "96", "o.bmp"])).is_err());
    }

    #[test]
    fn other_launch_arguments_are_not_thumbnail_requests() {
        assert!(thumbnail_request(&args(&[])).unwrap().is_none());
        assert!(thumbnail_request(&args(&["a.png"])).unwrap().is_none());
        assert!(
            thumbnail_request(&args(&["--open", "a.png"]))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn explorer_unicode_and_metacharacters_remain_a_single_path() {
        let path = OsString::from("C:\\中文 空格 & (素材)\\🌿.PNG");
        assert_eq!(
            open_path(&["--open".into(), path.clone()]).unwrap(),
            Some(PathBuf::from(&path))
        );
        assert_eq!(
            open_path(std::slice::from_ref(&path)).unwrap(),
            Some(PathBuf::from(path))
        );
        assert_eq!(
            open_path(&["--open".into(), "--image.png".into()]).unwrap(),
            Some("--image.png".into())
        );
    }
    #[test]
    fn missing_extra_and_unknown_options_are_rejected() {
        for args in [
            vec!["--open"],
            vec!["a.png", "b.png"],
            vec!["--open", "a.png", "b.png"],
            vec!["--unknown"],
            vec!["--open", ""],
        ] {
            assert!(open_path(&args.into_iter().map(OsString::from).collect::<Vec<_>>()).is_err());
        }
        assert_eq!(open_path(&[]).unwrap(), None);
    }
}
