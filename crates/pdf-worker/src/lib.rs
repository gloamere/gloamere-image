//! Out-of-process PDF rasterising.
//!
//! PDF parsing is the one format where a crash or an unbounded allocation is a
//! realistic outcome, so the page never touches the viewer process. A helper
//! executable is asked for one page at one size, writes raw BGRA to a file, and
//! exits; the viewer applies a timeout and kills it if it overruns. That is the same
//! shape GuoheView uses (`pdfdecode.exe`, 83 KB, no third-party code).
//!
//! This module is the *contract* only — pure encoding and validation, no WinRT and
//! no process spawning — so the request/response format can be tested exhaustively
//! without a PDF, a desktop session, or a child process.

/// Largest page edge the viewer will ask for; anything larger is a malformed request.
pub const MAX_EDGE: u32 = 8192;
/// A worker that writes more than this is treated as hostile.
pub const MAX_OUTPUT_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Job {
    pub page: u32,
    pub edge: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobError {
    EdgeOutOfRange(u32),
    ZeroPage,
    OutputTooLarge(u64),
    DimensionsMismatch,
    Truncated,
}

impl std::fmt::Display for JobError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EdgeOutOfRange(edge) => write!(f, "页面尺寸越界：{edge}"),
            Self::ZeroPage => write!(f, "页码必须从 1 开始"),
            Self::OutputTooLarge(bytes) => write!(f, "PDF 输出过大：{bytes} 字节"),
            Self::DimensionsMismatch => write!(f, "PDF 输出尺寸与请求不符"),
            Self::Truncated => write!(f, "PDF 输出被截断"),
        }
    }
}

impl std::error::Error for JobError {}

impl Job {
    /// A PDF page index is 1-based; page 0 is a programming error, not a clamp case.
    pub fn new(page: u32, edge: u32) -> Result<Self, JobError> {
        if page == 0 {
            return Err(JobError::ZeroPage);
        }
        if !(16..=MAX_EDGE).contains(&edge) {
            return Err(JobError::EdgeOutOfRange(edge));
        }
        Ok(Self { page, edge })
    }

    /// Command line handed to the helper: two independent numeric arguments, so no
    /// path or shell metacharacter can ever reach it.
    pub fn arguments(&self) -> [String; 2] {
        [self.page.to_string(), self.edge.to_string()]
    }
}

/// Validate the raster the helper produced before the viewer maps it.
///
/// The helper reports only dimensions; the payload length is the byte count of the
/// file, so a short write is caught here instead of as a GPU upload of garbage.
pub fn validate_output(width: u32, height: u32, bytes: u64) -> Result<u64, JobError> {
    if width == 0 || height == 0 || width > MAX_EDGE || height > MAX_EDGE {
        return Err(JobError::DimensionsMismatch);
    }
    let expected = u64::from(width) * u64::from(height) * 4;
    if expected > MAX_OUTPUT_BYTES {
        return Err(JobError::OutputTooLarge(expected));
    }
    if bytes != expected {
        return Err(JobError::Truncated);
    }
    Ok(expected)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_indices_start_at_one() {
        assert_eq!(Job::new(0, 1024), Err(JobError::ZeroPage));
        assert_eq!(Job::new(1, 1024).map(|job| job.page), Ok(1));
    }

    #[test]
    fn edge_is_bounded_on_both_sides() {
        assert_eq!(Job::new(1, 0), Err(JobError::EdgeOutOfRange(0)));
        assert_eq!(Job::new(1, 15), Err(JobError::EdgeOutOfRange(15)));
        assert_eq!(
            Job::new(1, MAX_EDGE + 1),
            Err(JobError::EdgeOutOfRange(MAX_EDGE + 1))
        );
        assert!(Job::new(1, MAX_EDGE).is_ok());
        assert!(Job::new(1, 1024).is_ok());
    }

    #[test]
    fn arguments_are_plain_integers() {
        let job = Job::new(7, 2048).expect("valid job");
        assert_eq!(job.arguments(), ["7".to_string(), "2048".to_string()]);
    }

    #[test]
    fn a_short_raster_is_rejected() {
        let expected = validate_output(100, 50, 100 * 50 * 4).expect("complete raster");
        assert_eq!(expected, 20_000);
        assert_eq!(validate_output(100, 50, 19_999), Err(JobError::Truncated));
        assert_eq!(validate_output(100, 50, 0), Err(JobError::Truncated));
    }

    #[test]
    fn degenerate_and_oversized_dimensions_are_rejected() {
        assert_eq!(validate_output(0, 10, 0), Err(JobError::DimensionsMismatch));
        assert_eq!(
            validate_output(MAX_EDGE + 1, 10, 0),
            Err(JobError::DimensionsMismatch)
        );
    }
}
pub mod supervisor;

#[cfg(windows)]
pub mod raster;
