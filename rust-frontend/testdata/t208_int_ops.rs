fn main() {
    let x: i32 = 10;
    let y: i32 = 3;
    let r = x.checked_add(y);
    println!("{}", r.unwrap_or(0));
    let r2 = x.checked_div(0);
    println!("{}", r2.is_none());
    let s = x.saturating_sub(100);
    println!("{}", s);
    let a: i32 = 2000000000;
    let b: i32 = 2000000000;
    let w = a.wrapping_add(b);
    println!("{}", w);
    // overflow
    let c: i32 = 2000000000;
    let d: i32 = 2000000000;
    let r3 = c.checked_add(d);
    println!("{}", r3.is_none());
    let s2 = c.saturating_add(d);
    println!("{}", s2);
    let z: i32 = -2147483648;
    let r4 = z.checked_neg();
    println!("{}", r4.is_none());
    let s3 = z.saturating_abs();
    println!("{}", s3);
}
