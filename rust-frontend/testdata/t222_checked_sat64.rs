fn main() {
    let x: i64 = 9223372036854775807;
    let r = x.checked_add(1);
    println!("{}", r.is_none());
    let s = x.saturating_add(1);
    println!("{}", s);
    let y: i64 = -9223372036854775807;
    let r2 = y.checked_sub(2);
    println!("{}", r2.is_none());
    let s2 = y.saturating_sub(2);
    println!("{}", s2);
    // in-range
    let a: i64 = 100;
    println!("{}", a.checked_add(200).unwrap_or(0));
    println!("{}", a.saturating_add(200));
}
