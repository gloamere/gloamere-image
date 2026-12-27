//! File-association planning.
//!
//! Registering an extension is a write to `HKCU\Software\Classes`, and an
//! application must never blindly take over extensions the user already assigned:
//! the honest contract is "claim what the user asked for, release what we own and
//! the user no longer wants, and never touch anything else".
//!
//! That contract is ordinary set arithmetic over a small state table, so it lives
//! here as pure data with no registry access at all. [`crate::registry`] reads the
//! real state, calls [`plan`], and writes the result.

use std::collections::BTreeSet;

/// ProgID prefix; the full ProgID is `GloamereImage.<ext>` with the dot removed.
pub const PROGID_PREFIX: &str = "GloamereImage";

/// CLSID of the Explorer thumbnail provider. Fixed so registrations written by one
/// build keep pointing at the next one.
pub const THUMBNAIL_CLSID: &str = "{6F3A1C71-7C1E-4D2B-9E52-3B9E4C8A1D07}";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupKey {
    Standard,
    Modern,
    Raw,
    Design,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Group {
    pub key: GroupKey,
    pub label: &'static str,
    pub extensions: &'static [&'static str],
}

const GROUPS: &[Group] = &[
    Group {
        key: GroupKey::Standard,
        label: "标准图片",
        extensions: &[
            ".jpg", ".jpeg", ".jpe", ".jfif", ".png", ".bmp", ".gif", ".tif", ".tiff", ".ico",
        ],
    },
    Group {
        key: GroupKey::Modern,
        label: "现代格式",
        extensions: &[".webp", ".avif", ".heic", ".heif", ".jxl", ".apng"],
    },
    Group {
        key: GroupKey::Raw,
        label: "RAW 格式",
        extensions: &[
            ".cr2", ".cr3", ".nef", ".arw", ".dng", ".raf", ".rw2", ".orf", ".pef", ".srw",
        ],
    },
    Group {
        key: GroupKey::Design,
        label: "设计 / 矢量",
        extensions: &[".psd", ".psb", ".eps", ".ai", ".svg", ".tga"],
    },
];

/// Extensions offered in the settings window, grouped for display.
pub fn groups() -> &'static [Group] {
    GROUPS
}

/// Extensions where registering our thumbnail handler actually buys something.
///
/// Windows already renders JPEG/PNG/BMP/GIF/TIFF/ICO thumbnails through WIC, so
/// claiming those would only add a handler that produces the same picture — and a
/// handler that fails would *replace* a working preview. Offer only decoders
/// that are wired to the headless thumbnail pipeline.
pub const THUMBNAIL_EXTENSIONS: &[&str] = &[
    ".cr2", ".nef", ".arw", ".dng", ".heic", ".heif", ".avif", ".apng", ".pdf",
];

/// Earlier versions offered these even though there was no working decoder.
/// A user may still remove an old registration, but never enable a new one.
pub const LEGACY_THUMBNAIL_EXTENSIONS: &[&str] = &[
    ".psd", ".psb", ".eps", ".ai", ".cr3", ".raf", ".rw2", ".orf", ".pef", ".srw", ".jxl", ".tga",
];

/// True when Explorer cannot produce this thumbnail without us.
pub fn needs_thumbnail_handler(extension: &str) -> bool {
    match normalize(extension) {
        Some(normalized) => THUMBNAIL_EXTENSIONS.contains(&normalized.as_str()),
        None => false,
    }
}

/// Every extension this build can meaningfully open, deduplicated and sorted.
pub fn all_extensions() -> Vec<&'static str> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for group in GROUPS {
        for extension in group.extensions {
            if seen.insert(*extension) {
                out.push(*extension);
            }
        }
    }
    out
}

/// Canonical form of an extension: lower case, single leading dot, no separators.
///
/// Returns `None` for anything that could not be a safe registry key child. A
/// user-typed extension reaching the registry unvalidated is a path-injection bug,
/// so this is strict on purpose: `[a-z0-9]` only, 1..=16 characters.
pub fn normalize(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let body = trimmed.strip_prefix('.').unwrap_or(trimmed);
    if body.is_empty() || body.len() > 16 {
        return None;
    }
    if !body.chars().all(|c| c.is_ascii_alphanumeric()) {
        return None;
    }
    Some(format!(".{}", body.to_ascii_lowercase()))
}

/// ProgID written as the default value of `.ext`.
pub fn prog_id(extension: &str) -> Option<String> {
    let extension = normalize(extension)?;
    Some(format!("{PROGID_PREFIX}{extension}"))
}

/// Who currently owns an extension.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Owner {
    /// Bound to this application's ProgID.
    Us,
    /// Bound to something else; the payload is the foreign ProgID.
    Other(String),
    Unset,
}

impl Owner {
    pub fn is_us(&self) -> bool {
        matches!(self, Self::Us)
    }
}

/// Registry state for one extension.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtensionState {
    pub extension: String,
    pub open_with: Owner,
}

/// What to do, in registry terms.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// Extensions to bind to us now, with the owner we displaced so the UI can
    /// report exactly what changed.
    pub claim: Vec<(String, Owner)>,
    /// Extensions already ours that the user still wants.
    pub keep: Vec<String>,
    /// Extensions we own that the user no longer wants.
    pub release: Vec<String>,
}

impl Plan {
    pub fn is_empty(&self) -> bool {
        self.claim.is_empty() && self.keep.is_empty() && self.release.is_empty()
    }

    pub fn changed(&self) -> bool {
        !self.claim.is_empty() || !self.release.is_empty()
    }
}

/// Diff desired extensions against the current registry state.
///
/// `current` may contain extensions this application never touches; those are
/// ignored unless they are also desired, which turns them into a `claim` with the
/// displaced owner recorded.
pub fn plan(current: &[ExtensionState], desired: &BTreeSet<String>) -> Plan {
    let mut plan = Plan::default();
    for extension in desired {
        let Some(normalized) = normalize(extension) else {
            continue;
        };
        let owner = current
            .iter()
            .find(|state| state.extension == normalized)
            .map(|state| state.open_with.clone())
            .unwrap_or(Owner::Unset);
        if owner.is_us() {
            plan.keep.push(normalized);
        } else {
            plan.claim.push((normalized, owner));
        }
    }
    for state in current {
        if state.open_with.is_us() && !desired.contains(&state.extension) {
            plan.release.push(state.extension.clone());
        }
    }
    plan.claim.sort_by(|left, right| left.0.cmp(&right.0));
    plan.keep.sort();
    plan.release.sort();
    plan
}

#[cfg(test)]
mod tests {
    use super::*;

    fn desired(list: &[&str]) -> BTreeSet<String> {
        list.iter().map(|value| (*value).to_string()).collect()
    }

    fn state(extension: &str, owner: Owner) -> ExtensionState {
        ExtensionState {
            extension: extension.into(),
            open_with: owner,
        }
    }

    #[test]
    fn extension_normalization_is_strict() {
        assert_eq!(normalize(".PNG").as_deref(), Some(".png"));
        assert_eq!(normalize("png").as_deref(), Some(".png"));
        assert_eq!(normalize("  .Cr3 ").as_deref(), Some(".cr3"));
        assert_eq!(normalize(""), None);
        assert_eq!(normalize("."), None);
        assert_eq!(normalize("..png"), None);
        assert_eq!(normalize(".pn g"), None);
        assert_eq!(normalize(".pn/g"), None);
        assert_eq!(normalize(".abcdefghijklmnopq"), None, "too long");
    }

    #[test]
    fn prog_id_uses_the_prefix_and_normalized_extension() {
        assert_eq!(prog_id(".PNG").as_deref(), Some("GloamereImage.png"));
        assert_eq!(prog_id("png").as_deref(), Some("GloamereImage.png"));
        assert_eq!(prog_id("p n g"), None);
    }

    #[test]
    fn unset_and_foreign_extensions_are_claimed_with_the_previous_owner() {
        let current = vec![
            state(".png", Owner::Unset),
            state(".jpg", Owner::Other("Photos".into())),
        ];
        let plan = plan(&current, &desired(&[".png", ".jpg"]));
        assert_eq!(
            plan.claim,
            vec![
                (".jpg".to_string(), Owner::Other("Photos".into())),
                (".png".to_string(), Owner::Unset)
            ]
        );
        assert!(plan.keep.is_empty());
        assert!(plan.release.is_empty());
        assert!(plan.changed());
    }

    #[test]
    fn our_extensions_are_kept_and_untouched_foreign_ones_ignored() {
        let current = vec![
            state(".png", Owner::Us),
            state(".bmp", Owner::Other("Paint".into())),
        ];
        let plan = plan(&current, &desired(&[".png"]));
        assert_eq!(plan.keep, vec![".png".to_string()]);
        assert!(plan.claim.is_empty());
        assert!(plan.release.is_empty());
        assert!(!plan.changed());
    }

    #[test]
    fn dropping_an_extension_releases_only_what_we_own() {
        let current = vec![
            state(".png", Owner::Us),
            state(".gif", Owner::Us),
            state(".bmp", Owner::Other("Paint".into())),
        ];
        let plan = plan(&current, &desired(&[".png"]));
        assert_eq!(plan.keep, vec![".png".to_string()]);
        assert_eq!(plan.release, vec![".gif".to_string()]);
        assert_eq!(plan.claim.len(), 0);
    }

    #[test]
    fn invalid_desired_entries_are_skipped_not_written() {
        let wanted: BTreeSet<String> = [".png", "..", "a b", ".pn/g"]
            .iter()
            .map(|value| (*value).to_string())
            .collect();
        let plan = plan(&[], &wanted);
        assert_eq!(plan.claim.len(), 1, "only .png survives: {plan:?}");
        assert_eq!(plan.claim[0].0, ".png");
    }

    #[test]
    fn planning_is_idempotent_and_sorted() {
        let current = vec![
            state(".png", Owner::Us),
            state(".jpg", Owner::Us),
            state(".webp", Owner::Unset),
        ];
        let wanted = desired(&[".webp", ".png", ".jpg"]);
        let first = plan(&current, &wanted);
        assert_eq!(first.keep, vec![".jpg".to_string(), ".png".to_string()]);
        assert_eq!(first.claim, vec![(".webp".to_string(), Owner::Unset)]);
        assert!(first.changed());
        // After the plan is applied every wanted extension is ours, so a second run
        // must produce no writes at all.
        let settled = vec![
            state(".jpg", Owner::Us),
            state(".png", Owner::Us),
            state(".webp", Owner::Us),
        ];
        let again = plan(&settled, &wanted);
        assert!(!again.changed(), "second run changes nothing: {again:?}");
    }

    #[test]
    fn groups_are_unique_non_empty_and_sorted_by_construction() {
        let all = all_extensions();
        assert!(all.len() >= 25, "expected broad coverage, got {all:?}");
        let unique: BTreeSet<_> = all.iter().collect();
        assert_eq!(unique.len(), all.len(), "duplicate extension across groups");
        for extension in &all {
            assert_eq!(
                normalize(extension).as_deref(),
                Some(*extension),
                "{extension} is not normalized"
            );
        }
        assert!(groups().iter().all(|group| !group.extensions.is_empty()));
    }

    #[test]
    fn only_formats_wic_cannot_render_get_a_thumbnail_handler() {
        // Claiming a WIC-native format would replace a working preview with ours.
        for native in [
            ".jpg", ".jpeg", ".png", ".bmp", ".gif", ".tif", ".tiff", ".ico",
        ] {
            assert!(!needs_thumbnail_handler(native), "{native} is WIC native");
        }
        for inactive in [
            ".psd", ".PSB", "cr3", ".jxl", ".tga", ".eps", ".raf", ".orf",
        ] {
            assert!(!needs_thumbnail_handler(inactive));
        }
        for ours in [
            ".dng", ".cr2", ".arw", ".nef", ".heic", ".heif", ".avif", ".pdf", ".apng",
        ] {
            assert!(needs_thumbnail_handler(ours), "{ours} needs our handler");
        }
        assert!(!needs_thumbnail_handler(".."));
        assert!(!needs_thumbnail_handler(".webp"), "WIC handles WebP");
        // Every registered candidate must be a normalized extension the planner can use.
        for extension in THUMBNAIL_EXTENSIONS {
            assert_eq!(
                normalize(extension).as_deref(),
                Some(*extension),
                "{extension} is not normalized"
            );
        }
    }
}
