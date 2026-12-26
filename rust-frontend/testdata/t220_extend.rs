fn main() {
    let mut v = vec![1, 2];
    v.extend(vec![3, 4]);
    println!("{}", v.len());
    let nv = v.len();
    for i in 0..nv {
        println!("{}", v[i]);
    }
    let mut w = vec![10];
    let src = vec![20, 30];
    w.extend(src);
    println!("{}", w.len());
    let nw = w.len();
    for i in 0..nw {
        println!("{}", w[i]);
    }
}
