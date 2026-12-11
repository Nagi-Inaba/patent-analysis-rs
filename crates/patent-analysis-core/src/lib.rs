#[cfg(not(windows))]
compile_error!("patent-analysis-rs supports Windows");

pub mod access;
mod atomic_output;
pub mod catalog;
mod csv_v1;
pub mod csv_v2;
pub mod errors;
mod json_v2;
mod unicode16;
pub use errors::InspectError;
pub use unicode16::casefold as python_casefold;
pub mod analyses;
pub mod canonical_v2;
pub mod contracts;
pub mod dataset;
pub mod diff;
pub mod inputs;
pub(crate) mod inventor;
pub mod merge;
mod normalize;
mod population;
pub mod provenance;
pub mod render;
pub mod skill_files;
mod text;
pub mod verify_report;
