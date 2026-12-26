fn main() {
    let mut v = vec![1, 2, 3];
    v.insert(1, 9);
    println!("{}", v.len());
    let nv = v.len();
    for i in 0..nv {
        println!("{}", v[i]);
    }
    let r = v.remove(0);
    println!("{}", r);
    println!("{}", v.len());
    let nv2 = v.len();
    for i in 0..nv2 {
        println!("{}", v[i]);
    }
}
