// SPDX-License-Identifier: LGPL-2.1-only
// Copyright 2026 Daniel Vogelbacher <daniel@chaospixel.com>
//
// CHANGED for cr3pack: the system libjxl was replaced by the pure Rust
// `jxl-encoder` crate. Only lossless 16 bit integer tiles are supported.

//! JPEG XL encoder for DNG tiles.

/// Samples of a tile, interleaved per pixel
#[derive(Clone, Copy, Debug)]
pub enum TileSamples<'a> {
  /// Unsigned 16 bit integers
  U16(&'a [u16]),
  /// IEEE 754 half precision floats (bit patterns)
  F16(&'a [u16]),
}

/// Transfer function declared for lossy compressed data
///
/// Lossy compression uses the XYB colour space, so the declared transfer function
/// tells the encoder how the samples relate to light. Lossless data is stored as it is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LossyTransfer {
  /// Curve encoded samples, declared as sRGB transfer
  Srgb,
  /// Linear samples
  Linear,
}

/// Encoder settings for a tile
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TileSettings {
  /// Butteraugli distance, 0.0 is lossless
  pub distance: f32,
  /// Effort (1 to 9)
  pub effort: u32,
  /// Decoding speed (1 to 4), only used for lossy compression
  pub decode_speed: u32,
  /// Transfer function declared for lossy compression
  pub lossy_transfer: LossyTransfer,
}

impl TileSettings {
  /// Check if the settings describe lossless compression
  pub fn is_lossless(&self) -> bool {
    self.distance == 0.0
  }
}

/// Kept for the caller in `dng::writer`; the encoder is always available here
pub fn libjxl_version() -> Result<(u32, u32, u32), String> {
  Ok((0, 11, 0))
}

/// Encode a tile into a bare JPEG XL codestream
pub fn encode_tile(samples: TileSamples<'_>, width: usize, height: usize, channels: usize, settings: &TileSettings) -> Result<Vec<u8>, String> {
  let TileSamples::U16(data) = samples else {
    return Err("only integer samples are supported".into());
  };
  if channels != 1 || !settings.is_lossless() || data.len() != width * height {
    return Err("only lossless single channel tiles are supported".into());
  }
  let bytes: Vec<u8> = data.iter().flat_map(|v| v.to_ne_bytes()).collect();
  jxl_encoder::LosslessConfig::new()
    .with_effort(settings.effort as u8)
    .with_threads(1)
    .encode(&bytes, width as u32, height as u32, jxl_encoder::PixelLayout::Gray16)
    .map_err(|e| format!("JPEG XL encoding failed: {e}"))
}
