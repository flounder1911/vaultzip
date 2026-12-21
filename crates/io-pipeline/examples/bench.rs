//! Pipeline overhead: `cargo run --release -p vaultzip-io-pipeline --example bench [GiB] [chunk MiB]`
use std::io::Read;
use std::time::Instant;
use vaultzip_io_pipeline::*;

struct Zeros(u64);
impl Read for Zeros {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        let n = (b.len() as u64).min(self.0) as usize;
        b[..n].fill(0x5a);
        self.0 -= n as u64;
        Ok(n)
    }
}

fn main() {
    let gib: u64 = std::env::args().nth(1).and_then(|a| a.parse().ok()).unwrap_or(1);
    let chunk_mib: usize = std::env::args().nth(2).and_then(|a| a.parse().ok()).unwrap_or(4);
    let total = gib << 30;
    let cfg = PipelineConfig { chunk_size: chunk_mib << 20, ..PipelineConfig::default() };
    let t = Instant::now();
    let mut sum = 0u64;
    let st = run_ordered(Zeros(total), &cfg, &NullObserver, |_, c| Ok(c.len() as u64), |n, _| { sum += n; Ok(()) }).unwrap();
    let s = t.elapsed().as_secs_f64();
    assert_eq!(sum, total);
    println!("{} GiB, {} MiB chunks, {} threads: {:.2}s = {:.2} GB/s ({} items, max_queue {})", gib, chunk_mib, st.threads, s, total as f64 / 1e9 / s, st.items, st.max_queue);
}
