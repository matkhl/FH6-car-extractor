use fh6_core::assets::parse_car_dir;
use std::collections::BTreeMap;
use std::path::Path;
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let d = std::env::args().nth(1).unwrap();
    let a = parse_car_dir("x", Path::new(&d))?;
    let mut per: BTreeMap<String,(usize,usize,[f32;3],[f32;3])> = BTreeMap::new();
    for m in &a.meshes {
        if let Some((mn,mx)) = m.bbox() {
            let e = per.entry(m.source.clone()).or_insert((0,0,[f32::INFINITY;3],[f32::NEG_INFINITY;3]));
            e.0+=1; e.1+=m.triangle_count();
            for i in 0..3 { e.2[i]=e.2[i].min(mn[i]); e.3[i]=e.3[i].max(mx[i]); }
        }
    }
    println!("{} meshes, {} warnings", a.meshes.len(), a.warnings.len());
    let mut rows: Vec<_> = per.into_iter().collect();
    rows.sort_by_key(|(_,v)| std::cmp::Reverse(v.1));
    for (src,v) in rows.iter().take(15) {
        println!("{:5} m {:7} t  min[{:6.2} {:6.2} {:6.2}] max[{:6.2} {:6.2} {:6.2}]  {}", v.0,v.1, v.2[0],v.2[1],v.2[2], v.3[0],v.3[1],v.3[2], src);
    }
    Ok(())
}
