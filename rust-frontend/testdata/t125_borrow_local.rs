// t125_borrow_local — a guard BOUND TO A LOCAL, the shape behind the
// histogram's 21 `&mut borrow (mutation through a borrow is not
// representable)` files:
//
//     NAMES.with(|a| {
//         let mut v = a.borrow_mut();
//         v.push(s.to_string());
//     });
//
// The local has no storage of its own. Under the Ty::Lock model the cell
// IS the value (one thread, nothing observes the borrow), so the binding
// becomes an ALIAS of the cell — typed as the WRAPPED value so the ordinary
// method arms dispatch — and every read, mutation and assignment through
// the local resolves to the cell's store entry (`alias_resolve`). Before
// this the local was a COPY: the push wrote the copy and the cell kept its
// old contents.
//
// Resolved sites: the value read (`getVar`/`arrayItems`), `push` / `extend`
// / `clear` targets, `len`, `is_empty`, and assignment targets (`v = …`,
// `*v = …` — the latter keeps the cell's Lock type, which is what
// `via_guard` already meant). `mut` needs nothing: the write reaches the
// cell either way.
//
// Boundaries that still REFUSE, deliberately:
//   - the handle escaping as a reference argument (`&mut a.borrow_mut()` —
//     a callee mutating through it cannot be represented by a copy);
//   - `insert` / `contains` on a set-typed alias (no arm for the set
//     methods yet) — the wall case_lowering.rs:110 sits on.
use std::cell::RefCell;

thread_local! {
    static NAMES: RefCell<Vec<String>> = RefCell::new(Vec::new());
}

fn add(s: &str) {
    NAMES.with(|a| {
        let mut v = a.borrow_mut();
        v.push(s.to_string());
    });
}

fn main() {
    add("a");
    add("b");
    println!("n={}", NAMES.with(|a| a.borrow().len()));

    // clear, then refill through the SAME alias — the two writes must land
    // in the cell in order, not in a copy of it
    NAMES.with(|a| {
        let mut v = a.borrow_mut();
        v.clear();
        v.push("z".to_string());
    });
    println!("n={}", NAMES.with(|a| a.borrow().len()));

    // a SHARED borrow read through a local, used as a condition
    NAMES.with(|a| {
        let v = a.borrow();
        if v.is_empty() {
            println!("empty");
        } else {
            println!("not-empty");
        }
    });
}
