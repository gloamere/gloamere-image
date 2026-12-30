//! Custom viewer accelerators are independent of the system-wide capture
//! registration. Never overwrite a newer or unreadable settings file.
use super::{read_settings, write_settings};
use crate::{Result, ToolError};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::Path};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Toolbox,
    Capture,
    Pin,
    Library,
    Favorite,
    Read,
    Batch,
    Slide,
    Compare,
    Translate,
    Redact,
    Watermark,
    Join,
    Search,
    Qr,
    Pdf,
}
use Action::*;

pub const ALL: [Action; 16] = [
    Toolbox, Capture, Pin, Library, Favorite, Read, Batch, Slide, Compare, Translate, Redact,
    Watermark, Join, Search, Qr, Pdf,
];
impl Action {
    pub fn title(self) -> &'static str {
        match self {
            Toolbox => "图片工具箱",
            Capture => "开始截图",
            Pin => "独立贴图",
            Library => "图片库",
            Favorite => "收藏或取消收藏",
            Read => "连续阅读",
            Batch => "批量处理",
            Slide => "播放或停止幻灯片",
            Compare => "固定参考图",
            Translate => "离线翻译",
            Redact => "信息与遮盖",
            Watermark => "添加水印",
            Join => "图片拼接",
            Search => "批量识别与搜索",
            Qr => "生成二维码",
            Pdf => "合成 PDF",
        }
    }
    fn standard(self) -> &'static str {
        match self {
            Toolbox => "F7",
            Capture => "F8",
            Read => "F9",
            Slide => "F6",
            Library => "Ctrl+Shift+L",
            Favorite => "Ctrl+D",
            Batch => "Ctrl+Shift+B",
            Pin => "Ctrl+Shift+P",
            Compare => "Ctrl+Shift+A",
            _ => "",
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bindings {
    version: u8,
    changes: BTreeMap<Action, String>,
}
impl Default for Bindings {
    fn default() -> Self {
        Self {
            version: 1,
            changes: BTreeMap::new(),
        }
    }
}
fn invalid(text: &str) -> ToolError {
    ToolError::Invalid(text.to_owned())
}

pub fn valid_chord(chord: &str) -> bool {
    if chord.is_empty() {
        return true;
    }
    if matches!(
        chord,
        "Ctrl+K"
            | "Ctrl+F"
            | "Ctrl+O"
            | "Ctrl+C"
            | "Ctrl+V"
            | "Ctrl+S"
            | "Ctrl+T"
            | "Ctrl+W"
            | "Ctrl+X"
            | "Ctrl+Z"
            | "Ctrl+Y"
            | "Ctrl+Shift+T"
            | "Ctrl+Shift+S"
            | "Ctrl+Shift+Z"
            | "Ctrl+A"
            | "Alt+F4"
    ) {
        return false;
    }
    let mut key = chord;
    let mut main = false;
    for prefix in ["Ctrl+", "Alt+", "Shift+"] {
        if let Some(rest) = key.strip_prefix(prefix) {
            main |= prefix != "Shift+";
            key = rest;
        }
    }
    if matches!(key, "F3" | "F4" | "F6" | "F7" | "F8" | "F9" | "F12") {
        return true;
    }
    main && key.len() == 1
        && (key.as_bytes()[0].is_ascii_uppercase() || key.as_bytes()[0].is_ascii_digit())
}
impl Bindings {
    pub fn get(&self, id: Action) -> &str {
        self.changes.get(&id).map_or(id.standard(), String::as_str)
    }
    pub fn named(&self, id: Action, name: &str) -> String {
        let key = self.get(id);
        if key.is_empty() {
            name.to_owned()
        } else {
            format!("{name} · {key}")
        }
    }
    pub fn action(&self, key: &str) -> Option<Action> {
        if key.is_empty() {
            return None;
        }
        ALL.into_iter().find(|&id| self.get(id) == key)
    }
    pub fn set(&mut self, id: Action, key: String) -> Result<()> {
        if !valid_chord(&key) {
            return Err(invalid(
                "请使用 Ctrl 或 Alt 组合字母或数字，也可使用未保留的功能键",
            ));
        }
        if let Some(conflict) = self.action(&key)
            && conflict != id
        {
            return Err(invalid(&format!("此按键已分配给「{}」", conflict.title())));
        }
        if key == id.standard() {
            self.changes.remove(&id);
        } else {
            self.changes.insert(id, key);
        }
        Ok(())
    }
    fn check(&self) -> Result<()> {
        if self.version != 1 {
            return Err(invalid("按键配置版本不受支持，已保留原文件"));
        }
        if ALL.into_iter().any(|id| {
            let key = self.get(id);
            !valid_chord(key) || !key.is_empty() && self.action(key) != Some(id)
        }) {
            return Err(invalid("按键配置有冲突，已保留原文件"));
        }
        Ok(())
    }
    pub fn load(path: &Path) -> Result<Self> {
        if !path.try_exists()? {
            return Ok(Self::default());
        }
        let value: Self = read_settings(path)?;
        value.check()?;
        Ok(value)
    }
    pub fn save(&self, path: &Path) -> Result<()> {
        self.check()?;
        Self::load(path)?;
        write_settings(path, self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shortcuts_reject_collisions_preserve_future_schemas_and_allow_unbinding() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("keys.json");
        let mut map = Bindings::load(&file).unwrap();
        assert!(map.set(Pin, "F8".into()).is_err());
        assert!(map.set(Translate, "Ctrl+S".into()).is_err());
        assert!(map.set(Translate, "Alt+F4".into()).is_err());
        assert!(map.set(Search, "Ctrl+Ctrl+K".into()).is_err());
        map.set(Capture, String::new()).unwrap();
        map.set(Search, "F8".into()).unwrap();
        map.save(&file).unwrap();
        let loaded = Bindings::load(&file).unwrap();
        assert_eq!(loaded.action("F8"), Some(Search));
        assert_eq!(loaded.action(""), None);
        std::fs::write(&file, br#"{"version":2,"changes":{}}"#).unwrap();
        assert!(map.save(&file).is_err());
        assert!(
            std::fs::read_to_string(&file)
                .unwrap()
                .contains("\"version\":2")
        );
    }
}
