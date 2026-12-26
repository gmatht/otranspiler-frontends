fn main() {
    // reverse sorted
    let mut v = vec![3, 2, 1];
    v.sort();
    let nv = v.len();
    for i in 0..nv {
        println!("{}", v[i]);
    }
    // duplicates
    let mut w = vec![2, 1, 2, 1];
    w.sort();
    let nw = w.len();
    for i in 0..nw {
        println!("{}", w[i]);
    }
    // single
    let mut s = vec![9];
    s.sort();
    let ns = s.len();
    for i in 0..ns {
        println!("{}", s[i]);
    }
    // empty
    let mut e: Vec<i32> = vec![];
    e.sort();
    println!("{}", e.len());
    // strings
    let mut st = vec!["b".to_string(), "a".to_string(), "c".to_string()];
    st.sort();
    for x in st.iter() {
        println!("{}", x);
    }
}
