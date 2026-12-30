//! Copy-only photo and document tools. Callers keep the original alive until
//! a complete result is ready and choose whether to apply or export it.
pub mod compose;
pub mod pdf;
pub mod scan;
pub mod tone;
pub mod watermark;
use crate::{
    Cancellation, Result, ToolError,
    memory::{self, Pixels},
};
use image::{Rgba, RgbaImage};

fn invalid(message: &str) -> ToolError {
    ToolError::Invalid(message.to_string())
}
fn luma(p: &Rgba<u8>) -> u8 {
    ((54 * p[0] as u32 + 183 * p[1] as u32 + 19 * p[2] as u32 + 128) >> 8) as u8
}
