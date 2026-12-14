#![doc = include_str!("../README.md")]

mod criteria;
mod dictionary;
mod path_output;
mod search;

/// Project homepage shared by the CLI and desktop application.
pub const PROJECT_HOMEPAGE: &str = env!("CARGO_PKG_REPOSITORY");

pub use criteria::{
    MatchPattern, PrivateTag, SearchCriteria, TagCondition, TagExpression, TagSelector,
};
pub use dicom_core::{Tag, VR};
pub use dictionary::{Dictionary, DictionaryLoad, TagEntry};
pub use path_output::PathOutputRoot;
pub use search::{
    CancellationToken, CompleteReason, ResultDicomFile, ResultDicomItem, SearchError, SearchEvent,
    SearchIssue, SearchProgressEvent, SearchReport, SearchService, SearchSummary,
    reinterpret_value,
};
