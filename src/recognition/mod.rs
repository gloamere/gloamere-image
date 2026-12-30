//! On-demand, local recognition of the displayed pixels. All coordinates are in
//! source pixels, including results from a subregion. Text offsets count scalars
//! to match egui's CCursor (not UTF-8 bytes or UTF-16 code units).
mod codes;
mod engine;
pub mod index;
pub mod models;
pub mod office;
mod source;
mod worker;
pub use source::Source;
pub use worker::{Stream, recognize, stream_main, worker_main};

use crate::{
    Result, ToolError,
    memory::{self, Pixels},
};
use serde::{Deserialize, Serialize};
use std::ops::Range;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Zone {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl Zone {
    pub fn new(x: u32, y: u32, w: u32, h: u32) -> Self {
        Self { x, y, w, h }
    }
    pub fn right(self) -> u32 {
        self.x.saturating_add(self.w)
    }
    pub fn bottom(self) -> u32 {
        self.y.saturating_add(self.h)
    }
    pub fn clipped(self, [w, h]: [u32; 2]) -> Option<Self> {
        let width = self.right().min(w).checked_sub(self.x)?;
        let height = self.bottom().min(h).checked_sub(self.y)?;
        (width > 0 && height > 0).then(|| Self::new(self.x, self.y, width, height))
    }
    pub fn contains(self, x: f32, y: f32) -> bool {
        x >= self.x as f32
            && x < self.right() as f32
            && y >= self.y as f32
            && y < self.bottom() as f32
    }
    pub fn union(self, other: Self) -> Self {
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        Self::new(
            x,
            y,
            self.right().max(other.right()) - x,
            self.bottom().max(other.bottom()) - y,
        )
    }
    fn shift(&mut self, x: u32, y: u32) {
        self.x += x;
        self.y += y;
    }
    pub fn copy(self, source: &Pixels) -> Result<Pixels> {
        let r = self
            .clipped(source.dimensions().into())
            .ok_or_else(|| invalid("请在图片内框选"))?;
        let mut budget = memory::reserve(memory::rgba_bytes(r.w, r.h))?;
        let crop = image::imageops::crop_imm(&**source, r.x, r.y, r.w, r.h).to_image();
        Pixels::from_reserved(crop, &mut budget)
    }
}

fn invalid(reason: &str) -> ToolError {
    ToolError::Invalid(reason.into())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Line {
    pub text: String,
    pub bounds: Zone,
    pub glyphs: Vec<Zone>,
    pub score: f32,
}

impl Line {
    pub fn plain(text: &str, bounds: Zone) -> Self {
        let n = text.chars().count() as u32;
        let edge = |i: u32| bounds.x + bounds.w * i / n;
        let glyphs = (0..n)
            .map(|i| Zone::new(edge(i), bounds.y, (edge(i + 1) - edge(i)).max(1), bounds.h))
            .collect();
        Self {
            text: text.into(),
            bounds,
            glyphs,
            score: 1.,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Code {
    pub format: String,
    pub value: String,
    pub bounds: Zone,
}

#[derive(Default, Clone, Debug, Serialize, Deserialize)]
pub struct Document {
    pub lines: Vec<Line>,
    pub codes: Vec<Code>,
    pub truncated: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Text,
    Codes,
}

#[derive(Default, Clone, Copy, Debug, Eq, PartialEq)]
pub enum Layout {
    #[default]
    Lines,
    Single,
    Paragraphs,
}

#[derive(Default, Clone, Copy, Debug, Eq, PartialEq)]
pub enum Punctuation {
    #[default]
    Original,
    Chinese,
    English,
}

impl Punctuation {
    fn apply(self, ch: char, prev: Option<char>, next: Option<char>) -> char {
        let (from, to) = match self {
            Self::Original => return ch,
            Self::English => ("，。！？；：（）【】", ",.!?;:()[]"),
            Self::Chinese => (",.!?;:()[]", "，。！？；：（）【】"),
        };
        // Leave decimal separators, URLs, timestamps and identifiers intact.
        if self == Self::Chinese
            && (prev.is_some_and(|c| c.is_ascii_alphanumeric())
                && next.is_some_and(|c| c.is_ascii_alphanumeric())
                || next == Some('/'))
        {
            return ch;
        }
        from.chars()
            .zip(to.chars())
            .find_map(|(a, b)| (a == ch).then_some(b))
            .unwrap_or(ch)
    }
}

impl Document {
    pub fn from_lines(lines: Vec<Line>) -> Self {
        Self {
            lines,
            ..Default::default()
        }
    }
    pub fn flow(&self, layout: Layout) -> Flow {
        self.formatted(layout, Punctuation::Original)
    }
    pub fn formatted(&self, layout: Layout, marks: Punctuation) -> Flow {
        let mut out = Flow::default();
        for (i, line) in self.lines.iter().enumerate() {
            if i > 0 {
                let prev = &self.lines[i - 1];
                let a = prev.bounds;
                let b = line.bounds;
                let end = prev.text.chars().last();
                let start = line.text.chars().next();
                let same_row = a.bottom().min(b.bottom()).saturating_sub(a.y.max(b.y))
                    > a.h.min(b.h) / 2
                    && b.x.saturating_sub(a.right()) < a.h.max(b.h) * 3;
                let paragraph = !same_row
                    && (b.y > a.bottom() + a.h * 2 / 3
                        || b.x > a.x + a.h
                        || end.is_some_and(|c| "。！？.!?：:".contains(c)));
                let space = end.is_some_and(|c| c.is_ascii_alphanumeric())
                    && start.is_some_and(|c| c.is_ascii_alphanumeric());
                let join = match layout {
                    Layout::Lines if !same_row => "\n",
                    Layout::Paragraphs if paragraph => "\n\n",
                    _ if space || same_row => " ",
                    _ => "",
                };
                out.text.push_str(join);
                out.boxes.extend(join.chars().map(|_| None));
            }
            let first = out.boxes.len();
            let mut chars = line.text.chars().peekable();
            let mut prev = None;
            while let Some(c) = chars.next() {
                out.text.push(marks.apply(c, prev, chars.peek().copied()));
                prev = Some(c);
            }
            out.boxes.extend(line.glyphs.iter().copied().map(Some));
            out.runs.push((line.bounds, first..out.boxes.len()));
        }
        out
    }
}

#[derive(Default, Debug)]
pub struct Flow {
    pub text: String,
    pub boxes: Vec<Option<Zone>>,
    pub runs: Vec<(Zone, Range<usize>)>,
}
impl Flow {
    /// Keep original geometry for unchanged text and single-character corrections.
    /// Inserted text has no corresponding pixels.
    pub fn correct(&mut self, edited: &str) {
        let prefix = self
            .text
            .chars()
            .zip(edited.chars())
            .take_while(|(a, b)| a == b)
            .count();
        let n = edited.chars().count();
        let old = self.boxes.len();
        let suffix = self
            .text
            .chars()
            .rev()
            .zip(edited.chars().rev())
            .take(old.min(n) - prefix)
            .take_while(|(a, b)| a == b)
            .count();
        if old != n {
            self.boxes.splice(
                prefix..old - suffix,
                std::iter::repeat_n(None, n - prefix - suffix),
            );
            let offset = |i: usize| {
                if i <= prefix {
                    i
                } else if i >= old - suffix {
                    n - (old - i)
                } else {
                    prefix
                }
            };
            for (_, range) in &mut self.runs {
                *range = offset(range.start)..offset(range.end);
            }
            self.runs.retain(|(_, range)| !range.is_empty());
        }
        self.text = edited.to_owned();
    }
    pub fn slice(&self, range: Range<usize>) -> String {
        self.text
            .chars()
            .skip(range.start)
            .take(range.len())
            .collect()
    }
    pub fn hit(&self, x: f32, y: f32) -> Option<usize> {
        self.runs
            .iter()
            .filter(|(r, _)| r.contains(x, y))
            .min_by(|(a, _), (b, _)| {
                (a.y as f32 + a.h as f32 * 0.5 - y)
                    .abs()
                    .total_cmp(&(b.y as f32 + b.h as f32 * 0.5 - y).abs())
            })
            .and_then(|(_, range)| {
                range
                    .clone()
                    .find(|&i| self.boxes[i].is_some_and(|r| r.contains(x, y)))
            })
    }
    pub fn nearest(&self, x: f32, y: f32) -> Option<usize> {
        self.hit(x, y).or_else(|| {
            let cost = |r: Zone| {
                let dx = x - x.clamp(r.x as f32, r.right() as f32);
                let dy = y - y.clamp(r.y as f32, r.bottom() as f32);
                dx * dx + 16. * dy * dy
            };
            let (_, run) = self
                .runs
                .iter()
                .min_by(|(a, _), (b, _)| cost(*a).total_cmp(&cost(*b)))?;
            run.clone()
                .filter(|&i| self.boxes[i].is_some())
                .min_by(|&a, &b| {
                    cost(self.boxes[a].unwrap()).total_cmp(&cost(self.boxes[b].unwrap()))
                })
        })
    }
    pub fn line_at(&self, at: usize) -> Range<usize> {
        self.runs
            .iter()
            .find(|(_, r)| r.contains(&at))
            .map(|(_, r)| r.clone())
            .unwrap_or(0..0)
    }
    pub fn spans(&self, range: Range<usize>) -> impl Iterator<Item = Zone> + '_ {
        self.runs.iter().filter_map(move |(_, r)| {
            let inside = r.start.max(range.start)..r.end.min(range.end);
            self.boxes
                .get(inside)?
                .iter()
                .flatten()
                .copied()
                .reduce(Zone::union)
        })
    }
}
