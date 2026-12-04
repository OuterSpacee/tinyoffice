//! tinyoffice: a small headless office-document engine.
//!
//! The library does no I/O of its own: callers pass bytes in and get bytes out.

// Drawing and layout helpers take coordinates and boxes as plain arguments;
// indexed loops over parallel columns read better than zipped iterators.
#![allow(clippy::too_many_arguments, clippy::needless_range_loop)]

pub mod app;
pub mod chart;
pub mod diff;
pub mod docx;
pub mod formula;
pub mod image;
pub mod json;
pub mod mcp;
pub mod opc;
pub mod pptx;
pub mod render;
pub mod sheet;
pub mod winansi;
pub mod xml;
pub mod zip;

use std::fmt;

#[derive(Debug, Clone, PartialEq)]
pub struct Error(pub String);

impl Error {
    pub fn new(msg: impl Into<String>) -> Error {
        Error(msg.into())
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;
