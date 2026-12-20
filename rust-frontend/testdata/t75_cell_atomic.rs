// t75_cell_atomic — interior-mutability under the single-threaded store
// model: an atomic cell IS its integer (load reads it, store writes it,
// fetch_add returns the PREVIOUS value through a hoisted read-then-add),
// and a lock/cell guard IS the wrapped value, so `.lock().unwrap()` /
// `.get()` collapse to the receiver and `.set(v)` to an assignment.
// Nothing can interleave between the two fetch_add stores, Rust's
// Ordering argument has no runtime effect, and a poisoned guard cannot
// exist here (a panic while holding exits the process before any code
// could observe the cell again) — each erasure is exact, not a guess.
use std::cell::Cell;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

static HITS: AtomicUsize = AtomicUsize::new(10);
static FLAG: AtomicBool = AtomicBool::new(false);
static BASE: Mutex<i64> = Mutex::new(5);

fn main() {
    let first = HITS.fetch_add(1, Ordering::Relaxed);
    let second = HITS.fetch_add(3, Ordering::Relaxed);
    FLAG.store(true, Ordering::SeqCst);
    let on = FLAG.load(Ordering::SeqCst);
    let base = *BASE.lock().unwrap();
    let scale = Cell::new(2);
    let inner = scale.get();
    scale.set(inner * 4);
    let mut total = 0;
    for i in 0..3 {
        let v = HITS.fetch_add(1, Ordering::Relaxed);
        total += v;
    }
    println!(
        "{} {} {} {} {} {} {}",
        first,
        second,
        on,
        base,
        scale.get(),
        total,
        HITS.load(Ordering::SeqCst)
    );
}