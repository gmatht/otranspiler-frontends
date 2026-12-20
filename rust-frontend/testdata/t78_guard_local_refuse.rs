// t78_guard_local_refuse — the standing boundary of the guard-write
// lowering: a guard BOUND TO A LOCAL is a COPY under the Ty::Lock model
// (`let g = M.lock().unwrap()` reads the wrapped value out), so `*g = 3`
// would write the local and Rust would write the CELL. Aliasing the two
// would be a guess; a bare path is not an acquisition chain. REFUSE >
// GUESS — the emit must fail.
use std::sync::Mutex;

static M: Mutex<i64> = Mutex::new(0);

fn main() {
    let g = M.lock().unwrap();
    *g = 3;
    println!("{}", *g);
}