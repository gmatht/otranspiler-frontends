fn main() {
    let mut v = vec![1, 2];
    v.resize(4, 0);
    println!("{}", v.len());
    for i in 0..v.len() {
        println!("{}", v[i]);
    }
    let mut w = vec![1, 2, 3, 4];
    w.resize(2, 0);
    println!("{}", w.len());
    for x in w.iter() {
        println!("{}", x);
    }
}
