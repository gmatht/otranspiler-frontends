fn main() {
    let mut v = vec![1, 2, 3, 4, 5];
    let d: Vec<i32> = v.drain(1..3).collect();
    println!("{}", d.len());
    let nd = d.len();
    for i in 0..nd {
        println!("{}", d[i]);
    }
    println!("{}", v.len());
    let nv = v.len();
    for i in 0..nv {
        println!("{}", v[i]);
    }
}
