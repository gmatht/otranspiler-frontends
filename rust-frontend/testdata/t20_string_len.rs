// t20_string_len — `String::from` and `.len()` on a String now lower.
// Output matches rustc.
//
// Oracle: native rustc compile+run vs A1 -> ESTree -> JS.

fn main() {
    let s = String::from("hi");
    let n = s.len();
    println!("{}", n);
}
// expected-stdout:
// 2
