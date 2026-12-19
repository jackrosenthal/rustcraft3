//! Converts BLP files to PNG: blp2png <in.blp> <out.png> ...
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    for p in a.chunks(2) {
        let data = std::fs::read(&p[0]).unwrap();
        let img = &w3_formats::blp::decode_texture(&p[0], &data).unwrap()[0];
        image::save_buffer(&p[1], &img.rgba, img.width, img.height, image::ExtendedColorType::Rgba8).unwrap();
    }
}
