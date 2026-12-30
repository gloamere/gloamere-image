//! Desktop pixels, window hit testing and explicit hotkey registration.
use crate::{Result, ToolError, recognition::Zone};
use serde::{Deserialize, Serialize};
pub mod history;
pub mod stitch;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Bounds {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}
impl Bounds {
    pub fn contains(self, [x, y]: [i32; 2]) -> bool {
        x >= self.x
            && y >= self.y
            && x < self.x.saturating_add_unsigned(self.w)
            && y < self.y.saturating_add_unsigned(self.h)
    }
    pub fn union(self, b: Self) -> Self {
        let x = self.x.min(b.x);
        let y = self.y.min(b.y);
        Self {
            x,
            y,
            w: self
                .x
                .saturating_add_unsigned(self.w)
                .max(b.x.saturating_add_unsigned(b.w))
                .abs_diff(x),
            h: self
                .y
                .saturating_add_unsigned(self.h)
                .max(b.y.saturating_add_unsigned(b.h))
                .abs_diff(y),
        }
    }
    pub fn local(self, b: Self) -> Option<Zone> {
        let x = self.x.max(b.x);
        let y = self.y.max(b.y);
        let w = b.x.saturating_add_unsigned(b.w).saturating_sub(x);
        let h = b.y.saturating_add_unsigned(b.h).saturating_sub(y);
        if w <= 0 || h <= 0 {
            return None;
        }
        Zone::new(x.abs_diff(self.x), y.abs_diff(self.y), w as u32, h as u32)
            .clipped([self.w, self.h])
    }
    pub fn crop(self, z: Zone) -> Self {
        Self {
            x: self.x.saturating_add_unsigned(z.x),
            y: self.y.saturating_add_unsigned(z.y),
            w: z.w,
            h: z.h,
        }
    }
    pub fn checked_bytes(self) -> Result<u64> {
        let count = u64::from(self.w) * u64::from(self.h);
        if count == 0 || count > 32_000_000 || self.w.max(self.h) > 32768 {
            return Err(ToolError::Invalid(
                "截图范围过大，请先选择单个显示器".into(),
            ));
        }
        Ok(count * 4)
    }
}

pub struct Desktop {
    pub all: Bounds,
    pub screens: Vec<Bounds>,
    pub windows: Vec<Bounds>,
    pub cursor: [i32; 2],
}
impl Desktop {
    pub fn screen(&self, at: [i32; 2]) -> Bounds {
        self.screens
            .iter()
            .copied()
            .find(|b| b.contains(at))
            .unwrap_or(self.all)
    }
    pub fn hover(&self, base: Bounds, pt: [i32; 2], window: bool) -> Option<Zone> {
        let target = if window {
            self.windows.iter().copied().find(|b| b.contains(pt))
        } else {
            None
        };
        base.local(target.unwrap_or_else(|| self.screen(pt)))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    Start,
    PinClipboard,
    TogglePins,
    RecoverPins,
    Show,
    Quit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hotkey {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub key: u8,
}
impl Hotkey {
    pub fn default_keys() -> [Self; 4] {
        (*b"1234").map(|key| Self {
            ctrl: true,
            alt: false,
            shift: true,
            key,
        })
    }
    pub fn label(self) -> String {
        format!(
            "{}{}{}{}",
            if self.ctrl { "Ctrl+" } else { "" },
            if self.alt { "Alt+" } else { "" },
            if self.shift { "Shift+" } else { "" },
            self.key as char
        )
    }
    pub fn valid(self) -> bool {
        (self.ctrl || self.alt) && (self.key.is_ascii_uppercase() || self.key.is_ascii_digit())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Options {
    pub shortcuts: bool,
    pub keys: [Hotkey; 4],
    pub history: bool,
    pub days: u32,
    pub delay: u32,
    pub snap: bool,
    pub hide_viewer: bool,
    pub pick_text: bool,
    pub tray: bool,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            shortcuts: false,
            keys: Hotkey::default_keys(),
            history: false,
            days: 14,
            delay: 3,
            snap: true,
            hide_viewer: true,
            pick_text: false,
            tray: false,
        }
    }
}
impl Options {
    pub fn validate(&self) -> Result<()> {
        for (i, k) in self.keys.iter().enumerate() {
            if !k.valid() || self.keys[..i].contains(k) {
                return Err(ToolError::Invalid(
                    "快捷键重复或无效，请使用 Ctrl 或 Alt 组合键".into(),
                ));
            }
        }
        if !(1..=90).contains(&self.days) || !(1..=60).contains(&self.delay) {
            return Err(ToolError::Invalid("延时或保留天数超出范围".into()));
        }
        Ok(())
    }
    pub fn load(path: &std::path::Path) -> Result<Self> {
        if !path.try_exists()? {
            return Ok(Self::default());
        }
        let o: Self = crate::settings::read_settings(path)?;
        o.validate()?;
        Ok(o)
    }
    pub fn save(&self, path: &std::path::Path) -> Result<()> {
        self.validate()?;
        Self::load(path)?;
        crate::settings::write_settings(path, self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clips_offscreen_windows_in_negative_desktop_coordinates() {
        let left = Bounds {
            x: -1600,
            y: -80,
            w: 1600,
            h: 900,
        };
        let right = Bounds {
            x: 0,
            y: 0,
            w: 1920,
            h: 1080,
        };
        let d = Desktop {
            all: left.union(right),
            screens: vec![left, right],
            windows: vec![
                Bounds {
                    x: -1700,
                    y: -50,
                    w: 200,
                    h: 160,
                },
                left,
            ],
            cursor: [-1520, 0],
        };
        assert_eq!(
            d.all,
            Bounds {
                x: -1600,
                y: -80,
                w: 3520,
                h: 1160
            }
        );
        assert_eq!(
            d.hover(d.all, d.cursor, true),
            Some(Zone::new(0, 30, 100, 160))
        );
        assert_eq!(
            d.hover(d.all, d.cursor, false),
            Some(Zone::new(0, 0, 1600, 900))
        );
        assert_eq!(d.all.crop(d.all.local(right).unwrap()), right);
        assert_eq!(left.local(right), None);
        assert_eq!(d.screen([0, 0]), right);
    }
    #[test]
    fn invalid_large_desktops_do_not_allocate() {
        assert!(
            Bounds {
                w: u32::MAX,
                h: u32::MAX,
                ..Bounds::default()
            }
            .checked_bytes()
            .is_err()
        );
        assert!(Bounds::default().checked_bytes().is_err());
    }
}
