// t77_guard_write — a write THROUGH a lock guard: `*M.lock().unwrap() =
// v` and `*M.lock().unwrap() += n` both land on the cell, because the
// guard IS the wrapped value (the Ty::Lock model). Exact single-threaded:
// the deref aliases the cell itself, so there is no intermediate another
// thread could observe. The cell KEEPS its Lock type across the write —
// only the wrapped value changes, so every later `.lock()` still
// resolves.
use std::sync::Mutex;

static COUNT: Mutex<i64> = Mutex::new(0);
static NAME: Mutex<String> = Mutex::new(String::new());

fn bump(n: i64) {
    *COUNT.lock().unwrap() += n;
}

fn main() {
    *COUNT.lock().unwrap() = 10;
    bump(5);
    let seen = *COUNT.lock().unwrap();
    *NAME.lock().unwrap() = String::from("go");
    println!("{} {} {}", seen, *COUNT.lock().unwrap(), *NAME.lock().unwrap());
}