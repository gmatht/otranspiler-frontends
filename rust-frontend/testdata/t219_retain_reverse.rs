fn main() {
    let mut v = vec![1, 2, 3, 4];
    v.retain(|x| *x > 2);
    println!("{}", v.len());
    let nv = v.len();
    for i in 0..nv {
        println!("{}", v[i]);
    }
    v.reverse();
    println!("{}", v.len());
    let nv2 = v.len();
    for i in 0..nv2 {
        println!("{}", v[i]);
    }
    let mut e: Vec<i32> = vec![];
    e.retain(|x| *x > 0);
    println!("{}", e.len());
}
