//! The compressed JSON blobs and the stat map inside home messages.
use std::{collections::BTreeMap, io::Write};

use anyhow::{Context, Result, ensure};
use flate2::{Compression, Decompress, FlushDecompress, Status, write::ZlibEncoder};
use serde_json::Value;

use crate::protocol::stream::{Reader, Writer};

// Match the ByteStream's field bound, including the inflated representation.
pub(super) const MAX_JSON_BLOB: u64 = 1 << 20;

/// BE32 container length, LE32 JSON length, then level-9 zlib compact UTF-8 JSON.
pub(super) fn write_json_blob(w: &mut Writer, v: &Value) {
    let json = serde_json::to_vec(v).expect("serializing a JSON Value to Vec cannot fail");
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::best());
    encoder.write_all(&json).expect("zlib writing to Vec");
    let compressed = encoder.finish().expect("zlib finishing into Vec");
    w.int((4 + compressed.len()) as u32)
        .raw(&(json.len() as u32).to_le_bytes())
        .raw(&compressed);
}

/// Reads the shared JSON blob container, validating both lengths and the zlib stream.
pub(super) fn read_json_blob(r: &mut Reader) -> Result<Value> {
    let bytes = r.bytes()?.context("JSON blob must not be null")?;
    decode_json_blob(bytes)
}

pub(super) fn decode_json_blob(bytes: &[u8]) -> Result<Value> {
    let mut blob = Reader::new(bytes);
    let expected = u32::from_le_bytes(blob.array()?) as u64;
    ensure!(
        expected <= MAX_JSON_BLOB,
        "JSON blob inflated length {expected} too large"
    );
    // The remaining bytes are exactly one zlib stream, not another ByteStream field.
    let compressed = blob.raw(bytes.len() - 4)?;
    let mut decoder = Decompress::new(true);
    let mut json = vec![0; expected as usize + 1];
    let status = decoder
        .decompress(compressed, &mut json, FlushDecompress::Finish)
        .context("inflating JSON blob")?;
    json.truncate(decoder.total_out() as usize);
    ensure!(
        status == Status::StreamEnd,
        "JSON blob zlib stream is incomplete"
    );
    ensure!(
        json.len() as u64 == expected,
        "JSON blob length mismatch: declared {expected}, inflated {}",
        json.len()
    );
    ensure!(
        decoder.total_in() == compressed.len() as u64,
        "trailing bytes after JSON blob zlib stream"
    );
    let value: Value = serde_json::from_slice(&json).context("invalid JSON in blob")?;
    ensure!(value.is_object(), "JSON blob root must be an object");
    Ok(value)
}

pub(super) fn write_avatar_stats(w: &mut Writer, stats: &BTreeMap<u32, u32>) {
    w.vint(stats.len().try_into().expect("stats count fits u32"));
    for (&id, &quantity) in stats {
        w.vint(id).vint(quantity);
    }
}

pub(super) fn read_avatar_stats(r: &mut Reader) -> Result<BTreeMap<u32, u32>> {
    let count = r.vint()?;
    ensure!(
        count <= MAX_JSON_BLOB as u32,
        "avatar stats count too large"
    );
    let mut stats = BTreeMap::new();
    for _ in 0..count {
        let id = r.vint()?;
        let quantity = r.vint()?;
        ensure!(
            stats.insert(id, quantity).is_none(),
            "duplicate avatar stat ID {id}"
        );
    }
    Ok(stats)
}
