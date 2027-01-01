//! faultvet: a stateless, privacy-safe crash and build-error debugger.
//!
//! Pipeline: capture -> strip ANSI -> scrub -> distill -> 3-lane search -> dossier.
//! Everything after [`scrub`] only ever sees scrubbed text.

pub mod ansi;
pub mod capture;
pub mod cli;
pub mod client_config;
pub mod distill;
pub mod doctor;
pub mod dossier;
pub mod mcp;
pub mod output;
pub mod paint;
pub mod pipeline;
pub mod repro;
pub mod run;
pub mod scrub;
pub mod search;
pub mod shrink;
