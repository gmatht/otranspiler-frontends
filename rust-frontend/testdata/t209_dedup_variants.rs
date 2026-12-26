fn main() {
    // basic
    let mut v = vec![1, 2, 2, 3, 3, 3, 4];
    v.dedup();
    println!("{}", v.len());
    let n = v.len();
    for i in 0..n {
        println!("{}", v[i]);
    }
    // empty
    let mut e: Vec<i32> = vec![];
    e.dedup();
    println!("{}", e.len());
    // single
    let mut s: Vec<i32> = vec![5];
    s.dedup();
    println!("{}", s.len());
    let ns = s.len();
    for i in 0..ns {
        println!("{}", s[i]);
    }
    // no dup
    let mut nd: Vec<i32> = vec![1, 2, 3];
    nd.dedup();
    println!("{}", nd.len());
    let nnd = nd.len();
    for i in 0..nnd {
        println!("{}", nd[i]);
    }
}
