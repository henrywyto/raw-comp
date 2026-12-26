//! Compression for Canon CR3 raw files. See README.md.
pub mod archive;
pub mod coder;
pub mod container;
pub mod crx;
pub mod dng;
pub mod job;
pub mod kernel;
pub mod lattice;
pub mod model;
pub mod small;
#[cfg(test)]
mod tests;

