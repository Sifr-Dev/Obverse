//! Obverse: prove that Cargo build scripts rerun for every input that changes
//! their output — and only those inputs.

pub mod check;
pub mod directives;
pub mod model;
pub mod pipeline;
pub mod report;
pub mod trace;
pub mod util;
pub mod verify;

pub use check::{CheckOptions, CheckReport};
pub use trace::{TraceMode, Wire};
