// t100_array_and_int_ops — dedup, split_off, drain, resize, swap_remove,
// sort, checked/saturating/wrapping integer ops.
fn main() {
    // dedup
    let mut v = vec![1, 2, 2, 3, 3, 4];
    v.dedup();
    let n = v.len();
    for i in 0..n {
        println!("{}", v[i]);
    }
    // split_off
    let mut v2 = vec![1, 2, 3, 4];
    let t = v2.split_off(2);
    println!("{}", v2.len());
    println!("{}", t.len());
    // drain
    let mut v3 = vec![1, 2, 3, 4, 5];
    let d = v3.drain(1..3);
    for x in d {
        println!("{}", x);
    }
    println!("{}", v3.len());
    // resize grow
    let mut v4 = vec![1, 2];
    v4.resize(4, 0);
    println!("{}", v4.len());
    // resize shrink
    let mut v5 = vec![1, 2, 3, 4];
    v5.resize(2, 0);
    println!("{}", v5.len());
    // swap_remove
    let mut v6 = vec![10, 20, 30];
    let sr = v6.swap_remove(0);
    println!("{}", sr);
    println!("{}", v6.len());
    // sort
    let mut v7 = vec![3, 1, 2];
    v7.sort();
    let n7 = v7.len();
    for i in 0..n7 {
        println!("{}", v7[i]);
    }
    // checked
    let x: i32 = 10;
    let y: i32 = 3;
    let r = x.checked_add(y);
    println!("{}", r.unwrap_or(0));
    let r2 = x.checked_div(0);
    println!("{}", r2.is_none());
    // saturating
    let s = x.saturating_sub(100);
    println!("{}", s);
    // wrapping
    let a: i32 = 2000000000;
    let b: i32 = 2000000000;
    let w = a.wrapping_add(b);
    println!("{}", w);
}