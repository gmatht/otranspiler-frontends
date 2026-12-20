// t140_tuple_payload_element — a tuple pattern with a nested payload
// pattern as one element (mirrors the slice plan's element support).
//
// The element `(Ir::Str(f, _))` adopts into its own temp (slot 0 is
// the tag) and the arm takes it apart with the ordinary tag+slot
// machinery; the other element `n` binds by position.
//
// Oracle: native rustc compile+run vs A1 -> ESTree -> JS.

enum Ir {
    Str(String, usize),
    Num(usize),
}

fn main() {
    let p = (Ir::Str("cmd".to_string(), 1), 2);
    let r = match p {
        (Ir::Str(f, _), n) => format!("{} {}", f, n),
        _ => "other".to_string(),
    };
    println!("{}", r);
}
// expected-stdout:
// cmd 2
