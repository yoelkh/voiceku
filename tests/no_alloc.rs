//! Jalur audio tidak boleh mengalokasikan memori: allocator penghitung memastikan
//! `Chain::process` tidak pernah memanggil alloc/realloc setelah konstruksi.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use voice_changer::dsp::Chain;
use voice_changer::params::{ENGINE_VOCODER, Settings, presets};

struct Counting;
static ALLOCS: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        ALLOCS.fetch_add(1, Relaxed);
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        ALLOCS.fetch_add(1, Relaxed);
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static A: Counting = Counting;

#[test]
fn process_never_allocates() {
    let input: Vec<f32> = (0..48000).map(|i| ((i as f32 * 0.02).sin() + (i as f32 * 0.31).sin()) * 0.2).collect();
    let mut all: Vec<Settings> = presets().into_iter().map(|p| p.1).collect();
    all.push(Settings { pitch: 3.0, formant: -2.0, engine: ENGINE_VOCODER, gate_db: -40.0, echo_mix: 0.4, radio_mix: 0.5, ring_mix: 0.2, ..Settings::default() });
    let mut chain = Chain::new(48000.0);
    let mut buf = input.clone();
    let before = ALLOCS.load(Relaxed);
    // Ganti preset di tengah jalan juga (reset mesin tidak boleh mengalokasi).
    for s in &all {
        for blk in buf.chunks_mut(48) {
            chain.process(blk, s);
        }
    }
    let after = ALLOCS.load(Relaxed);
    assert_eq!(after - before, 0, "jalur audio mengalokasi {} kali", after - before);
}
