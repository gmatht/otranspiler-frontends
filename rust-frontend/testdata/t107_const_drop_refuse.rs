// t107_const_drop_refuse — the read-side twin of t106.
//
// Dropping an unlowerable const from the globals is only safe because a
// READ of the name refuses: every bare-path arm falls through to the
// store (`getVar` in value position, `${name}` in a condition, an arith
// Var) for ANY name it does not recognise, so a dropped item would
// otherwise answer "" for a value the program never assigned — silent,
// and worse than the refusal that dropped it. Hence `dropped_items`
// checked at all four read sites.
//
// The emit MUST fail, naming the item. rustc accepts this file (an
// unused-const warning only), so the refusal is the frontend's, not the
// parser's.
const BIG: i128 = 1i64 as i128;

fn main() {
    let v = BIG;
    println!("{v}");
}
