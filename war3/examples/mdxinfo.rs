//! Prints a model's parts: mdxinfo <datadir> <model path in the archives>
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let data = war3::data::GameData::open(std::path::Path::new(&a[1]), false).unwrap();
    let bytes = data.chain.read(&a[2]).unwrap();
    let m = w3_formats::mdx::Model::parse(&bytes).unwrap();
    println!("geosets {} materials {} bones {} particles1 {} particles2 {} ribbons {} sequences {:?}", m.geosets.len(), m.materials.len(), m.bones.len(), m.particle_emitters.len(), m.particle_emitters2.len(), m.ribbon_emitters.len(), m.sequences.iter().map(|s| s.name.clone()).collect::<Vec<_>>());
}
