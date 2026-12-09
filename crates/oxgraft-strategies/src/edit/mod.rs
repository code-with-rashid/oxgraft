mod apply_patch;
pub mod hashline;
mod search_replace;
mod tolerant;
mod typographic;
mod whole_file;

pub use apply_patch::ApplyPatch;
pub use hashline::Hashline;
pub use search_replace::SearchReplace;
pub use tolerant::Tolerant;
pub use whole_file::WholeFile;
