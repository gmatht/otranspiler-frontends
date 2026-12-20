// t124_local_with — the `thread_local!` state idiom: `CELL.with(|p| …)`.
//
// `thread_local! { static X: Cell<T> = …; }` already lowered (the macro's
// contents splice in as ordinary statics), so the FIRST blocker on every
// file that uses the pattern was the accessor itself:
//
//     MODE.with(|m| m.replace(mode))
//
// Under the Ty::Lock model the cell IS the store variable — one thread, so
// nothing can observe a borrow — which makes the accessor no operation at
// all: the closure's parameter is SUBSTITUTED with the cell's own path and
// the body lowers in place (`local_with_body`). `p.get()` then reads the
// cell, `p.set(v)` assigns it, `p.replace(v)` becomes the read-then-write
// pair, `*p.borrow_mut() = v` lands on `guard_cell_target`, and
// `p.borrow().len()` reads the same value.
//
// REFUSE > GUESS holds at the boundaries: the handle is refused if it
// ESCAPES (a bare argument to a call, a return value, an array/tuple
// element, a whole `let`/assign right-hand side) — in Rust the parameter is
// `&Cell<T>`, and a callee could write through it later, which the store's
// copied text would not reflect — and if the name is REBOUND anywhere in the
// body (the substitution is syntactic, so a shadowed name would be rewritten
// too).
//
// Three traps had to be fixed before the output matched rustc:
//
//   1. An array-valued STATIC's initializer was a plain Assign, which
//      writes only the scalar slot: the arrays store stayed unwritten, so
//      the first `arrayItems` read saw "" and the earlier element vanished
//      on the next append (`n=1`, `no-x`). It seeds through setArray now,
//      unwrapping Ty::Lock first (the lock adds no storage of its own).
//   2. `borrow()` / `borrow_mut()` typed as the LOCK, so a following
//      `.contains(k)` / `.len()` / `.push(v)` could not reach the
//      array/string arms. A borrow is a VIEW of the value, not the lock,
//      and no `.unwrap()` can follow it (`Ref` has none), so it types as
//      the INNER type — while `lock()` / `read()` / `write()` still keep
//      the lock, because `.lock().unwrap()` strips it one layer at a time.
//   3. A guard over an array-valued cell yielded the SCALAR view (element 0
//      / the joined text), so `NAMES.borrow().len()` counted "x y" as one
//      element. It reads through arrayItems now.
use std::cell::{Cell, RefCell};

#[derive(Clone, Copy)]
enum Mode {
    Fold,
    Flip,
}

thread_local! {
    static MODE: Cell<Mode> = Cell::new(Mode::Fold);
    static NAMES: RefCell<Vec<String>> = RefCell::new(Vec::new());
}

fn push_name(s: &str) {
    NAMES.with(|a| a.borrow_mut().push(s.to_string()));
}

fn mode() -> Mode {
    MODE.with(|m| m.get())
}

fn set_mode(m: Mode) -> Mode {
    MODE.with(|slot| slot.replace(m))
}

fn main() {
    push_name("x");
    push_name("y");
    if NAMES.with(|a| a.borrow().contains(&"x".to_string())) {
        println!("has-x");
    } else {
        println!("no-x");
    }
    let prev = set_mode(Mode::Flip);
    match prev {
        Mode::Fold => println!("prev-fold"),
        Mode::Flip => println!("prev-flip"),
    }
    match mode() {
        Mode::Fold => println!("now-fold"),
        Mode::Flip => println!("now-flip"),
    }
    MODE.with(|m| m.set(Mode::Fold));
    if NAMES.with(|a| a.borrow().contains(&"y".to_string())) {
        println!("has-y");
    }
    println!("n={}", NAMES.with(|a| a.borrow().len()));
}
