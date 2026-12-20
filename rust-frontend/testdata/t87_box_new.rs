// t87_box_new — `Box::new(v)` in value position, the first blocker of
// the parser/redirect family (Box::new tops the enum-payload class:
// `RedirectOperator::ProcessSubstitutionInput(Box::new(cmd))`,
// `Command::Background(Box::new(c))` …). std_ctor_value now lowers it
// as IDENTITY — the same single-threaded transparency argument the
// Atomic*/Mutex/Cell arms already use: nothing observes the value
// between wrap and unwrap, Box moves what it holds on assignment (a
// store through the box and a store through its contents alias one
// place), and A1 does not model destructor timing on either side.
//
// Exercised here: a plain boxed int read back through `*b` (identity
// deref, inside arithmetic), a boxed string read as itself, a Box in
// struct-field position, and a doubly-boxed value through `**n`.
// Method calls through the box (s.len()) still refuse honestly —
// receiver-method provenance, not the box.
fn main() {
    let b = Box::new(40);
    println!("{}", *b + 2);
    let s = Box::new(String::from("hello"));
    println!("{}", s);
    let w = W {
        v: Box::new(7),
        name: Box::new(String::from("x")),
    };
    println!("{}", w.name);
    let n = Box::new(Box::new(9));
    println!("{}", **n);
}
struct W {
    v: Box<i32>,
    name: Box<String>,
}
// expected-stdout:
// 42
// hello
// x
// 9