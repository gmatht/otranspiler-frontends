// t140_tuple_or_pat_refuse — a tuple pattern element that is an
// or-pattern refuses: the runtime's test grammar has no `|` operator,
// so the or-pattern's condition cannot be emitted. Same rule as a
// slice pattern element (see the slice plan's element handling).
enum Ir {
    Str(String, usize),
    Num(usize),
}

fn main() {
    let p = (Ir::Num(7), 2);
    let r = match p {
        (Ir::Num(7) | Ir::Num(8), b) => b,
        _ => 0,
    };
    println!("{}", r);
}
