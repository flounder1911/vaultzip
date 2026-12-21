//! Streaming output side (CRC, count, sink, 32 KiB window) and the true-position serial
//! decoder used by `inflate_serial` and by the stitcher's fallback path.

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::Error;
use crate::inflate::{Event, Inflater};

pub(crate) const WINDOW: usize = 32768;
/// Serial decode buffer: window + this much output between sink calls.
const SERIAL_SPAN: usize = 1 << 20;

pub(crate) struct Out<'s> {
    sink: &'s mut dyn FnMut(&[u8]) -> io::Result<()>,
    crc: crc32fast::Hasher,
    pub(crate) total: u64,
    /// The last (up to) 32 KiB of output.
    pub(crate) window: Vec<u8>,
}

impl<'s> Out<'s> {
    pub(crate) fn new(sink: &'s mut dyn FnMut(&[u8]) -> io::Result<()>) -> Self {
        Out { sink, crc: crc32fast::Hasher::new(), total: 0, window: Vec::with_capacity(WINDOW) }
    }

    pub(crate) fn emit(&mut self, data: &[u8]) -> Result<(), Error> {
        if data.is_empty() {
            return Ok(());
        }
        self.crc.update(data);
        self.total += data.len() as u64;
        (self.sink)(data).map_err(Error::Sink)
    }

    /// Emit bytes whose CRC was already computed elsewhere.
    pub(crate) fn emit_with_crc(&mut self, data: &[u8], crc: &crc32fast::Hasher) -> Result<(), Error> {
        if data.is_empty() {
            return Ok(());
        }
        self.crc.combine(crc);
        self.total += data.len() as u64;
        (self.sink)(data).map_err(Error::Sink)
    }

    pub(crate) fn crc(&self) -> u32 {
        self.crc.clone().finalize()
    }
}

pub(crate) fn data_err(msg: &'static str) -> Error {
    Error::Data(msg.to_string())
}

/// Decode from the true block boundary `start` (history = `out.window`) to the first block
/// boundary at or after `target`, or to the end of the final block. Streams to `out`.
/// Returns the boundary reached and whether the final block ended there.
pub(crate) fn decode_range(
    inf: &mut Inflater<'_>,
    buf: &mut Vec<u8>,
    start: u64,
    target: u64,
    out: &mut Out<'_>,
    cancel: &AtomicBool,
) -> Result<(u64, bool), Error> {
    inf.reset(start);
    if buf.len() < WINDOW + SERIAL_SPAN {
        buf.resize(WINDOW + SERIAL_SPAN, 0);
    }
    let w = out.window.len();
    buf[..w].copy_from_slice(&out.window);
    let mut base = w;
    let mut o = w;
    loop {
        match inf.run(&mut buf[..], &mut o, 0).map_err(data_err)? {
            Event::BlockEnd => {
                let p = inf.bit_pos();
                if inf.last() || p >= target {
                    out.emit(&buf[base..o])?;
                    out.window.clear();
                    out.window.extend_from_slice(&buf[o.saturating_sub(WINDOW)..o]);
                    return Ok((p, inf.last()));
                }
                if cancel.load(Ordering::Relaxed) {
                    return Err(Error::Cancelled);
                }
            }
            Event::Full => {
                out.emit(&buf[base..o])?;
                if cancel.load(Ordering::Relaxed) {
                    return Err(Error::Cancelled);
                }
                buf.copy_within(o - WINDOW..o, 0);
                base = WINDOW;
                o = WINDOW;
            }
        }
    }
}
