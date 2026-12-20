// t64_iflet_tuple — `if let Some((a, b)) = pair` lowers like rustc.
//
// Under the None≡"" convention Some(v) IS v, so the Some layer is
// transparent and the tuple payload's elements bind by position:
// `let pair = Some((1, 2)); if let Some((a, b)) = pair` binds a=1, b=2
// and prints `1 2`.
fn main() {
    let pair = Some((1, 2));
    if let Some((a, b)) = pair {
        println!("{} {}", a, b);
    }
}
